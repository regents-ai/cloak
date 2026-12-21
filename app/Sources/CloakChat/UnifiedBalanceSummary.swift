import Foundation

public struct UnifiedBalanceSummary: Sendable, Equatable {
    public enum ChainID: String, CaseIterable, Identifiable, Sendable {
        case arc, base, tempo, ethereum
        public var id: String { rawValue }
        public var name: String { meta.0 }
        public var assetLabel: String { meta.1 }
        private var meta: (String, String) {
            switch self {
            case .arc: ("Arc", "USDC")
            case .base: ("Base", "USDC · Cloud wallets")
            case .tempo: ("Tempo", "USDC.e · Boundless")
            case .ethereum: ("Ethereum", "ETH · Anon Inference")
            }
        }
    }

    public struct ChainRow: Identifiable, Sendable, Equatable {
        public let id: ChainID, name: String, assetLabel: String, amountText: String
        public var detailText: String? = nil
        public let hasBalance: Bool
    }

    public enum ProviderID: String, CaseIterable, Identifiable, Sendable {
        case boundless, near, surplus, venice, zkapi
        public var id: String { rawValue }
        public var name: String { meta.0 }
        public var privacyTag: String { meta.1 }
        private var meta: (String, String) {
            switch self {
            case .boundless: ("Boundless", "Tempo or Base")
            case .near: ("NEAR AI", "Hardware-attested · E2EE")
            case .surplus: ("Surplus", "Order-book · Base USDC x402 / Key")
            case .venice: ("Venice", "Zero-retention · DIEM / Credits or Base USDC")
            case .zkapi: ("Anon Inference", "Unlinkable ZK · ETH + Tor")
            }
        }
    }

    public struct ProviderRow: Identifiable, Sendable, Equatable {
        public let id: ProviderID, name: String, privacyTag: String, statusText: String, isReady: Bool
    }

    public struct Inputs: Sendable, Equatable {
        public var profile: SecurityProfile, boundlessDepositMicroUSD: UInt64, boundlessWalletMicroUSD: UInt64
        public var boundlessBaseMicroUSD: UInt64?
        public var veniceCreditMicroUSD: UInt64, veniceWalletMicroUSD: UInt64, veniceKeySaved: Bool, veniceUsesKey: Bool
        public var veniceAccountDIEMMicroUSD: UInt64?, veniceAccountUSDMicroUSD: UInt64?, veniceAccountBundledMicroUSD: UInt64?
        public var veniceAccountAccessPermitted: Bool?, veniceAccountExpired: Bool, veniceAccountCheckFailed: Bool
        public var surplusCreditMicroUSD: UInt64, surplusWalletMicroUSD: UInt64, surplusKeySaved: Bool, surplusUsesKey: Bool
        public var arcBridgeMicroUSD: UInt64, nearKeySaved: Bool, nearKeyRejected: Bool, boundlessReadFailed: Bool
        public var zkAPIPrivateGwei: UInt64, zkAPIFundingWei: UInt64, zkAPIFundingGwei: UInt64?, zkAPIDepositExpired: Bool, zkAPIDepositClosed: Bool, zkAPIReadFailed: Bool

        public init(
            profile: SecurityProfile = .privateCloud, boundlessDepositMicroUSD: UInt64 = 0, boundlessWalletMicroUSD: UInt64 = 0, boundlessReadFailed: Bool = false,
            boundlessBaseMicroUSD: UInt64? = nil,
            veniceCreditMicroUSD: UInt64 = 0, veniceWalletMicroUSD: UInt64 = 0, veniceKeySaved: Bool = false, veniceUsesKey: Bool = false,
            veniceAccountDIEMMicroUSD: UInt64? = nil, veniceAccountUSDMicroUSD: UInt64? = nil, veniceAccountBundledMicroUSD: UInt64? = nil,
            veniceAccountAccessPermitted: Bool? = nil, veniceAccountExpired: Bool = false, veniceAccountCheckFailed: Bool = false,
            surplusCreditMicroUSD: UInt64 = 0, surplusWalletMicroUSD: UInt64 = 0, surplusKeySaved: Bool = false, surplusUsesKey: Bool = false,
            arcBridgeMicroUSD: UInt64 = 0, nearKeySaved: Bool = false, nearKeyRejected: Bool = false,
            zkAPIPrivateGwei: UInt64 = 0, zkAPIFundingWei: UInt64 = 0, zkAPIFundingGwei: UInt64? = nil,
            zkAPIDepositExpired: Bool = false, zkAPIDepositClosed: Bool = false, zkAPIReadFailed: Bool = false
        ) {
            self.profile = profile; self.boundlessDepositMicroUSD = boundlessDepositMicroUSD; self.boundlessWalletMicroUSD = boundlessWalletMicroUSD; self.boundlessReadFailed = boundlessReadFailed
            self.boundlessBaseMicroUSD = boundlessBaseMicroUSD
            self.veniceCreditMicroUSD = veniceCreditMicroUSD; self.veniceWalletMicroUSD = veniceWalletMicroUSD; self.veniceKeySaved = veniceKeySaved; self.veniceUsesKey = veniceUsesKey
            self.veniceAccountDIEMMicroUSD = veniceAccountDIEMMicroUSD; self.veniceAccountUSDMicroUSD = veniceAccountUSDMicroUSD; self.veniceAccountBundledMicroUSD = veniceAccountBundledMicroUSD
            self.veniceAccountAccessPermitted = veniceAccountAccessPermitted; self.veniceAccountExpired = veniceAccountExpired; self.veniceAccountCheckFailed = veniceAccountCheckFailed
            self.surplusCreditMicroUSD = surplusCreditMicroUSD; self.surplusWalletMicroUSD = surplusWalletMicroUSD; self.surplusKeySaved = surplusKeySaved; self.surplusUsesKey = surplusUsesKey
            self.arcBridgeMicroUSD = arcBridgeMicroUSD; self.nearKeySaved = nearKeySaved; self.nearKeyRejected = nearKeyRejected; self.zkAPIPrivateGwei = zkAPIPrivateGwei
            self.zkAPIFundingWei = zkAPIFundingWei; self.zkAPIFundingGwei = zkAPIFundingGwei; self.zkAPIDepositExpired = zkAPIDepositExpired; self.zkAPIDepositClosed = zkAPIDepositClosed; self.zkAPIReadFailed = zkAPIReadFailed
        }
    }

    public let totalSpendableMicroUSD: UInt64, totalZkAPIGwei: UInt64, nearReady: Bool
    public let chains: [ChainRow], providers: [ProviderRow], readyProviderCount: Int, isLowBalance: Bool, exceedsBetaGuidance: Bool

    public init(inputs: Inputs) {
        let allowToken = inputs.profile.allowsTokenInference, allowNear = inputs.profile.allowsNear, allowZk = inputs.profile.allowsZkAPI
        let boundlessTotal = allowToken ? (inputs.boundlessDepositMicroUSD &+ inputs.boundlessWalletMicroUSD) : 0
        let veniceRailCredit = inputs.veniceUsesKey ? 0 : inputs.veniceCreditMicroUSD, veniceTotal = allowToken ? (veniceRailCredit &+ inputs.veniceWalletMicroUSD) : 0
        let surplusTotal = allowToken ? ((inputs.surplusUsesKey ? 0 : inputs.surplusCreditMicroUSD) &+ inputs.surplusWalletMicroUSD) : 0
        let boundlessBase = allowToken ? (inputs.boundlessBaseMicroUSD ?? 0) : 0
        let baseTotal = veniceTotal &+ surplusTotal &+ boundlessBase,
            arcTotal = (inputs.profile == .privateCloud) ? inputs.arcBridgeMicroUSD : 0
        let combinedUSD = boundlessTotal &+ baseTotal &+ arcTotal
        let fundingGwei = inputs.zkAPIFundingGwei ?? (inputs.zkAPIFundingWei / 1_000_000_000), combinedZkGwei = allowZk ? (inputs.zkAPIPrivateGwei &+ fundingGwei) : 0
        let isNearReady = allowNear && inputs.nearKeySaved && !inputs.nearKeyRejected

        totalSpendableMicroUSD = combinedUSD; totalZkAPIGwei = combinedZkGwei; nearReady = isNearReady
        isLowBalance = combinedUSD > 0 && combinedUSD < 1_000_000; exceedsBetaGuidance = combinedUSD > 50_000_000
        func row(_ id: ProviderID, _ status: String, _ ready: Bool) -> ProviderRow { ProviderRow(id: id, name: id.name, privacyTag: id.privacyTag, statusText: status, isReady: ready) }
        func chain(_ id: ChainID, _ amount: String, _ detail: String? = nil, _ has: Bool) -> ChainRow { ChainRow(id: id, name: id.name, assetLabel: id.assetLabel, amountText: amount, detailText: detail, hasBalance: has) }

        var rows: [ProviderRow] = []
        if allowToken {
            let b = inputs.boundlessReadFailed && boundlessTotal == 0 ? "Check failed" : inputs.boundlessDepositMicroUSD > 0 ? "\(Self.formatUSD(inputs.boundlessDepositMicroUSD)) deposit" : inputs.boundlessWalletMicroUSD > 0 ? "\(Self.formatUSD(inputs.boundlessWalletMicroUSD)) Tempo" : "Not funded"
            if inputs.boundlessBaseMicroUSD != nil {
                rows.append(row(.boundless, "\(Self.formatUSD(boundlessBase)) Base", boundlessBase >= 1_000))
            } else { rows.append(row(.boundless, b, boundlessTotal > 0 && !inputs.boundlessReadFailed)) }
        }
        if allowNear { rows.append(row(.near, !inputs.nearKeySaved ? "No API key" : inputs.nearKeyRejected ? "Key rejected" : "API key ready", isNearReady)) }
        if allowToken {
            let s = inputs.surplusUsesKey ? (inputs.surplusCreditMicroUSD > 0 ? "Key · \(Self.formatUSD(inputs.surplusCreditMicroUSD))" : (inputs.surplusKeySaved ? "API key ready" : "No API key")) : (inputs.surplusWalletMicroUSD > 0 ? "\(Self.formatUSD(inputs.surplusWalletMicroUSD)) Base" : "Not funded")
            rows.append(row(.surplus, s, surplusTotal > 0 || (inputs.surplusUsesKey && inputs.surplusKeySaved)))
            let (vStatus, vReady) = Self.veniceRow(inputs); rows.append(row(.venice, vStatus, vReady))
        }
        if allowZk {
            let (zStatus, zReady): (String, Bool) = inputs.zkAPIReadFailed && combinedZkGwei == 0 ? ("Check failed", false) : inputs.zkAPIDepositClosed ? ("Deposit closed", false)
                : inputs.zkAPIDepositExpired ? ("Deposit expired", false) : inputs.zkAPIPrivateGwei > 0 ? (Self.formatETH(gwei: combinedZkGwei), true)
                : fundingGwei > 0 ? ("\(Self.formatETH(gwei: fundingGwei)) · deposit needed", false) : ("Not funded", false)
            rows.append(row(.zkapi, zStatus, zReady))
        }
        providers = rows; readyProviderCount = rows.count(where: \.isReady)

        var chainRows: [ChainRow] = []
        if inputs.profile == .privateCloud { chainRows.append(chain(.arc, Self.formatUSD(arcTotal), nil, arcTotal > 0)) }
        if allowToken {
            var baseParts: [String] = []
            if boundlessBase > 0 { baseParts.append("\(Self.formatUSD(boundlessBase)) Boundless") }
            if veniceTotal > 0 { baseParts.append("\(Self.formatUSD(veniceTotal)) Venice") }
            if surplusTotal > 0 { baseParts.append("\(Self.formatUSD(surplusTotal)) Surplus") }
            let baseDetail: String? = baseParts.count > 1
                ? baseParts.joined(separator: " · ")
                : (boundlessBase > 0 ? "\(Self.formatUSD(boundlessBase)) Boundless"
                    : (inputs.veniceWalletMicroUSD > 0 && veniceRailCredit > 0
                        ? "\(Self.formatUSD(inputs.veniceWalletMicroUSD)) wallet · \(Self.formatUSD(veniceRailCredit)) credit" : nil))
            chainRows.append(chain(.base, Self.formatUSD(baseTotal), baseDetail, baseTotal > 0))
            let tempoDetail = inputs.boundlessWalletMicroUSD > 0 && inputs.boundlessDepositMicroUSD > 0 ? "\(Self.formatUSD(inputs.boundlessWalletMicroUSD)) wallet · \(Self.formatUSD(inputs.boundlessDepositMicroUSD)) deposit" : nil
            chainRows.append(chain(.tempo, Self.formatUSD(boundlessTotal), tempoDetail, boundlessTotal > 0))
        }
        if allowZk {
            let ethDetail = fundingGwei > 0 && inputs.zkAPIPrivateGwei > 0 ? "\(Self.formatETH(gwei: fundingGwei)) wallet · \(Self.formatETH(gwei: inputs.zkAPIPrivateGwei)) private" : nil
            chainRows.append(chain(.ethereum, Self.formatETH(gwei: combinedZkGwei), ethDetail, combinedZkGwei > 0))
        }
        chains = chainRows
    }

    private static func veniceRow(_ inputs: Inputs) -> (String, Bool) {
        if inputs.veniceUsesKey {
            if !inputs.veniceKeySaved { return ("No API key", false) }
            if inputs.veniceAccountExpired { return ("Key expired", false) }
            if inputs.veniceAccountCheckFailed { return ("Check failed", false) }
            if inputs.veniceAccountAccessPermitted == false { return ("Access denied", false) }
            guard inputs.veniceAccountAccessPermitted == true else { return ("Key saved", false) }
            if let d = inputs.veniceAccountDIEMMicroUSD, d > 0 { return ("DIEM · \(formatUSD(d))", true) }
            if let u = inputs.veniceAccountUSDMicroUSD, u > 0 { return ("Account · \(formatUSD(u))", true) }
            if let b = inputs.veniceAccountBundledMicroUSD, b > 0 { return ("Bundled · \(formatUSD(b))", true) }
            if inputs.veniceAccountDIEMMicroUSD != nil || inputs.veniceAccountUSDMicroUSD != nil || inputs.veniceAccountBundledMicroUSD != nil { return ("Account · $0.00", false) }
            return ("Account ready", true)
        }
        if inputs.veniceCreditMicroUSD > 0 { return ("\(formatUSD(inputs.veniceCreditMicroUSD)) credit", true) }
        if inputs.veniceWalletMicroUSD > 0 { return ("\(formatUSD(inputs.veniceWalletMicroUSD)) Base", true) }
        return ("Not funded", false)
    }

    public var formattedTotalUSD: String { Self.formatUSD(totalSpendableMicroUSD) }
    public var menuBadge: String? { totalSpendableMicroUSD > 0 ? formattedTotalUSD : nil }
    public var zkAPIETHText: String? { totalZkAPIGwei > 0 ? Self.formatETH(gwei: totalZkAPIGwei) : nil }
    public static func formatUSD(_ microUSD: UInt64) -> String {
        if microUSD > 0 && microUSD < 5_000 { return "<$0.01" }
        let q = microUSD / 10_000, (c, ov) = q.addingReportingOverflow(microUSD % 10_000 >= 5_000 ? 1 : 0)
        let whole = (ov ? UInt64.max / 100 : c / 100).formatted(.number.grouping(.automatic).locale(Locale(identifier: "en_US")))
        return "$\(whole).\(String(format: "%02llu", ov ? 99 : c % 100))"
    }
    public static func formatETH(gwei: UInt64) -> String {
        if gwei > 0 && gwei < 50_000 { return "<0.0001 ETH" }
        let eth = Double(gwei) / 1_000_000_000.0
        return "\(eth.formatted(.number.grouping(.automatic).precision(.fractionLength(eth >= 0.1 ? 3 : 4)).locale(Locale(identifier: "en_US")))) ETH"
    }
    public static func gwei(fromWeiString weiString: String?) -> UInt64 {
        guard let raw = weiString?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty, raw.utf8.allSatisfy({ (48...57).contains($0) }), let wei = UInt128(raw) else { return 0 }
        let g = wei / 1_000_000_000; return g > UInt128(UInt64.max) ? UInt64.max : UInt64(g)
    }
    public static func microUSD(fromDollars usd: Double?) -> UInt64 {
        guard let usd, usd.isFinite, usd > 0 else { return 0 }
        let scaled = (usd * 1_000_000.0).rounded()
        return scaled >= Double(UInt64.max) ? UInt64.max : UInt64(scaled)
    }
    public static func microUSD(fromDecimal usd: Decimal?) -> UInt64 {
        guard let usd, !usd.isNaN, usd > 0 else { return 0 }
        if usd >= Decimal(UInt64.max) / Decimal(1_000_000) { return UInt64.max }
        var scaled = usd * Decimal(1_000_000), rounded = Decimal()
        NSDecimalRound(&rounded, &scaled, 0, .plain)
        guard !rounded.isNaN, rounded > 0 else { return 0 }
        return rounded >= Decimal(UInt64.max) ? UInt64.max : NSDecimalNumber(decimal: rounded).uint64Value
    }
}
