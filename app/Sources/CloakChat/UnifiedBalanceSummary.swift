import Foundation

/// Honest, non-custodial wallet balance summary across Cloak's self-custodial
/// chains (`Arc`, `Base`, `Tempo`, `Ethereum`) and Private Cloud rails.
///
/// Accounting invariants:
/// - Sums USD-denominated stablecoin & credit balances in exact integer micro-USD
///   (`1 USD = 1_000_000` micro-USD) to avoid floating-point drift.
/// - Never fabricates an ETH/USD exchange rate from an external price oracle:
///   Ethereum (Anon Inference) ETH balances are displayed distinctly alongside the USD total.
/// - Respects `SecurityProfile` strictly (hides disabled chains/rails and excludes
///   their balances from the active summary).
public struct UnifiedBalanceSummary: Sendable, Equatable {
    public enum ChainID: String, CaseIterable, Identifiable, Sendable {
        case arc
        case base
        case tempo
        case ethereum

        public var id: String { rawValue }

        public var name: String {
            switch self {
            case .arc: "Arc"
            case .base: "Base"
            case .tempo: "Tempo"
            case .ethereum: "Ethereum"
            }
        }

        public var assetLabel: String {
            switch self {
            case .arc: "USDC"
            case .base: "USDC · Venice & Surplus"
            case .tempo: "USDC.e · Boundless"
            case .ethereum: "ETH · Anon Inference"
            }
        }
    }

    public struct ChainRow: Identifiable, Sendable, Equatable {
        public let id: ChainID
        public let name: String
        public let assetLabel: String
        public let amountText: String
        public let detailText: String?
        public let hasBalance: Bool

        public init(
            id: ChainID,
            name: String,
            assetLabel: String,
            amountText: String,
            detailText: String? = nil,
            hasBalance: Bool
        ) {
            self.id = id
            self.name = name
            self.assetLabel = assetLabel
            self.amountText = amountText
            self.detailText = detailText
            self.hasBalance = hasBalance
        }
    }

    public enum ProviderID: String, CaseIterable, Identifiable, Sendable {
        case boundless
        case near
        case surplus
        case venice
        case zkapi

        public var id: String { rawValue }

        public var name: String {
            switch self {
            case .boundless: "Boundless"
            case .near: "NEAR AI"
            case .surplus: "Surplus"
            case .venice: "Venice"
            case .zkapi: "Anon Inference"
            }
        }

        public var privacyTag: String {
            switch self {
            case .boundless: "Tempo USDC.e · MPP"
            case .near: "Hardware-attested · E2EE"
            case .surplus: "Order-book · Base USDC x402 / Key"
            case .venice: "Zero-retention · DIEM / Credits or Base USDC"
            case .zkapi: "Unlinkable ZK · ETH + Tor"
            }
        }
    }

    public struct ProviderRow: Identifiable, Sendable, Equatable {
        public let id: ProviderID
        public let name: String
        public let privacyTag: String
        public let statusText: String
        public let isReady: Bool

        public init(id: ProviderID, name: String, privacyTag: String, statusText: String, isReady: Bool) {
            self.id = id
            self.name = name
            self.privacyTag = privacyTag
            self.statusText = statusText
            self.isReady = isReady
        }
    }

    public struct Inputs: Sendable, Equatable {
        public var profile: SecurityProfile
        public var boundlessDepositMicroUSD: UInt64
        public var boundlessWalletMicroUSD: UInt64
        /// Prepaid Venice x402 wallet credit in micro-USD (kept distinct from Venice API-key account credits).
        public var veniceCreditMicroUSD: UInt64
        public var veniceWalletMicroUSD: UInt64
        public var veniceKeySaved: Bool
        public var veniceUsesKey: Bool
        /// Available daily DIEM credit on a connected Venice account key (`balances.DIEM`), in micro-USD.
        public var veniceAccountDIEMMicroUSD: UInt64?
        /// Available USD credit on a connected Venice account key (`balances.USD`), in micro-USD.
        public var veniceAccountUSDMicroUSD: UInt64?
        /// Available bundled credit on a connected Venice account key (`balances.BUNDLED_CREDITS`), in micro-USD.
        public var veniceAccountBundledMicroUSD: UInt64?
        /// Latest `accessPermitted` from `GET /api_keys/rate_limits` (`nil` when not checked yet).
        public var veniceAccountAccessPermitted: Bool?
        /// True when `keyExpiration` is in the past.
        public var veniceAccountExpired: Bool
        /// True when the latest account check failed (prevents inventing `$0.00` or claiming ready).
        public var veniceAccountCheckFailed: Bool
        public var surplusCreditMicroUSD: UInt64
        public var surplusWalletMicroUSD: UInt64
        public var surplusKeySaved: Bool
        public var surplusUsesKey: Bool
        public var arcBridgeMicroUSD: UInt64
        public var nearKeySaved: Bool
        /// True when NEAR AI explicitly rejected the saved API key (HTTP 401/403).
        public var nearKeyRejected: Bool
        /// True when the latest Boundless Tempo balance read failed and no live balance is cached.
        public var boundlessReadFailed: Bool
        public var zkAPIPrivateGwei: UInt64
        public var zkAPIFundingWei: UInt64
        /// Optional pre-converted gwei funding balance (supports >= 18.45 ETH without `UInt64` wei overflow).
        public var zkAPIFundingGwei: UInt64?
        /// True when the active zkAPI ETH deposit has passed its 30-day protocol expiry.
        public var zkAPIDepositExpired: Bool
        /// True when the zkAPI ETH deposit is closed on-chain (`state == .taken`).
        public var zkAPIDepositClosed: Bool
        /// True when the latest zkAPI read failed while unread.
        public var zkAPIReadFailed: Bool

        public init(
            profile: SecurityProfile = .privateCloud,
            boundlessDepositMicroUSD: UInt64 = 0,
            boundlessWalletMicroUSD: UInt64 = 0,
            boundlessReadFailed: Bool = false,
            veniceCreditMicroUSD: UInt64 = 0,
            veniceWalletMicroUSD: UInt64 = 0,
            veniceKeySaved: Bool = false,
            veniceUsesKey: Bool = false,
            veniceAccountDIEMMicroUSD: UInt64? = nil,
            veniceAccountUSDMicroUSD: UInt64? = nil,
            veniceAccountBundledMicroUSD: UInt64? = nil,
            veniceAccountAccessPermitted: Bool? = nil,
            veniceAccountExpired: Bool = false,
            veniceAccountCheckFailed: Bool = false,
            surplusCreditMicroUSD: UInt64 = 0,
            surplusWalletMicroUSD: UInt64 = 0,
            surplusKeySaved: Bool = false,
            surplusUsesKey: Bool = false,
            arcBridgeMicroUSD: UInt64 = 0,
            nearKeySaved: Bool = false,
            nearKeyRejected: Bool = false,
            zkAPIPrivateGwei: UInt64 = 0,
            zkAPIFundingWei: UInt64 = 0,
            zkAPIFundingGwei: UInt64? = nil,
            zkAPIDepositExpired: Bool = false,
            zkAPIDepositClosed: Bool = false,
            zkAPIReadFailed: Bool = false
        ) {
            self.profile = profile
            self.boundlessDepositMicroUSD = boundlessDepositMicroUSD
            self.boundlessWalletMicroUSD = boundlessWalletMicroUSD
            self.boundlessReadFailed = boundlessReadFailed
            self.veniceCreditMicroUSD = veniceCreditMicroUSD
            self.veniceWalletMicroUSD = veniceWalletMicroUSD
            self.veniceKeySaved = veniceKeySaved
            self.veniceUsesKey = veniceUsesKey
            self.veniceAccountDIEMMicroUSD = veniceAccountDIEMMicroUSD
            self.veniceAccountUSDMicroUSD = veniceAccountUSDMicroUSD
            self.veniceAccountBundledMicroUSD = veniceAccountBundledMicroUSD
            self.veniceAccountAccessPermitted = veniceAccountAccessPermitted
            self.veniceAccountExpired = veniceAccountExpired
            self.veniceAccountCheckFailed = veniceAccountCheckFailed
            self.surplusCreditMicroUSD = surplusCreditMicroUSD
            self.surplusWalletMicroUSD = surplusWalletMicroUSD
            self.surplusKeySaved = surplusKeySaved
            self.surplusUsesKey = surplusUsesKey
            self.arcBridgeMicroUSD = arcBridgeMicroUSD
            self.nearKeySaved = nearKeySaved
            self.nearKeyRejected = nearKeyRejected
            self.zkAPIPrivateGwei = zkAPIPrivateGwei
            self.zkAPIFundingWei = zkAPIFundingWei
            self.zkAPIFundingGwei = zkAPIFundingGwei
            self.zkAPIDepositExpired = zkAPIDepositExpired
            self.zkAPIDepositClosed = zkAPIDepositClosed
            self.zkAPIReadFailed = zkAPIReadFailed
        }
    }

    /// Combined USD balance in micro-USD across allowed USD-denominated rails.
    public let totalSpendableMicroUSD: UInt64
    /// Separate zkAPI ETH total in gwei (private deposit + funding wallet), nil when zero.
    public let totalZkAPIGwei: UInt64
    /// Whether NEAR AI has a saved API key (when allowed by profile).
    public let nearReady: Bool
    /// Per-chain wallet balances allowed under the current SecurityProfile
    /// (`Arc`, `Base`, `Tempo`, `Ethereum`).
    public let chains: [ChainRow]
    /// Equal alphabetical provider rows allowed under the current SecurityProfile.
    public let providers: [ProviderRow]
    /// Number of allowed providers currently funded or keyed and ready to use.
    public let readyProviderCount: Int
    /// True when USD rails hold > $0.00 but < $1.00.
    public let isLowBalance: Bool
    /// True when USD rails hold > $50.00 (beta small-balance reminder).
    public let exceedsBetaGuidance: Bool

    public init(inputs: Inputs) {
        let allowToken = inputs.profile.allowsTokenInference
        let allowNear = inputs.profile.allowsNear
        let allowZk = inputs.profile.allowsZkAPI

        let boundlessTotal = allowToken ? (inputs.boundlessDepositMicroUSD &+ inputs.boundlessWalletMicroUSD) : 0
        // Keep Venice API-key recurring credits (DIEM/USD/bundled) strictly out of the on-chain wallet total.
        // Only actual Base USDC wallet holdings + x402 prepaid wallet credits belong in the Base rail total.
        let veniceWalletRailCredit = inputs.veniceUsesKey ? 0 : inputs.veniceCreditMicroUSD
        let veniceTotal = allowToken ? (veniceWalletRailCredit &+ inputs.veniceWalletMicroUSD) : 0
        let surplusWalletRailCredit = inputs.surplusUsesKey ? 0 : inputs.surplusCreditMicroUSD
        let surplusTotal = allowToken ? (surplusWalletRailCredit &+ inputs.surplusWalletMicroUSD) : 0
        let baseTotal = veniceTotal &+ surplusTotal
        let arcTotal = (inputs.profile == .privateCloud) ? inputs.arcBridgeMicroUSD : 0

        let combinedUSD = boundlessTotal &+ baseTotal &+ arcTotal
        let fundingGwei = inputs.zkAPIFundingGwei ?? (inputs.zkAPIFundingWei / 1_000_000_000)
        let combinedZkGwei = allowZk ? (inputs.zkAPIPrivateGwei &+ fundingGwei) : 0
        let isNearReady = allowNear && inputs.nearKeySaved && !inputs.nearKeyRejected

        self.totalSpendableMicroUSD = combinedUSD
        self.totalZkAPIGwei = combinedZkGwei
        self.nearReady = isNearReady
        self.isLowBalance = combinedUSD > 0 && combinedUSD < 1_000_000
        self.exceedsBetaGuidance = combinedUSD > 50_000_000

        // Build provider rows in fixed order: Boundless, NEAR AI, Venice, Anon Inference.
        var rows: [ProviderRow] = []
        if allowToken {
            let ready = boundlessTotal > 0 && !inputs.boundlessReadFailed
            let status: String
            if inputs.boundlessReadFailed && boundlessTotal == 0 {
                status = "Check failed"
            } else if inputs.boundlessDepositMicroUSD > 0 {
                status = "\(Self.formatUSD(inputs.boundlessDepositMicroUSD)) deposit"
            } else if inputs.boundlessWalletMicroUSD > 0 {
                status = "\(Self.formatUSD(inputs.boundlessWalletMicroUSD)) Tempo"
            } else {
                status = "Not funded"
            }
            rows.append(ProviderRow(
                id: .boundless,
                name: ProviderID.boundless.name,
                privacyTag: ProviderID.boundless.privacyTag,
                statusText: status,
                isReady: ready
            ))
        }
        if allowNear {
            let status: String
            if !inputs.nearKeySaved {
                status = "No API key"
            } else if inputs.nearKeyRejected {
                status = "Key rejected"
            } else {
                status = "API key ready"
            }
            rows.append(ProviderRow(
                id: .near,
                name: ProviderID.near.name,
                privacyTag: ProviderID.near.privacyTag,
                statusText: status,
                isReady: isNearReady
            ))
        }
        if allowToken {
            let surplusReady = surplusTotal > 0 || (inputs.surplusUsesKey && inputs.surplusKeySaved)
            let surplusStatus: String
            if inputs.surplusUsesKey {
                if inputs.surplusCreditMicroUSD > 0 {
                    surplusStatus = "Key · \(Self.formatUSD(inputs.surplusCreditMicroUSD))"
                } else {
                    surplusStatus = inputs.surplusKeySaved ? "API key ready" : "No API key"
                }
            } else if inputs.surplusWalletMicroUSD > 0 {
                surplusStatus = "\(Self.formatUSD(inputs.surplusWalletMicroUSD)) Base"
            } else {
                surplusStatus = "Not funded"
            }
            rows.append(ProviderRow(
                id: .surplus,
                name: ProviderID.surplus.name,
                privacyTag: ProviderID.surplus.privacyTag,
                statusText: surplusStatus,
                isReady: surplusReady
            ))

            let ready: Bool
            let status: String
            if inputs.veniceUsesKey {
                if !inputs.veniceKeySaved {
                    ready = false
                    status = "No API key"
                } else if inputs.veniceAccountExpired {
                    ready = false
                    status = "Key expired"
                } else if inputs.veniceAccountCheckFailed {
                    ready = false
                    status = "Check failed"
                } else if inputs.veniceAccountAccessPermitted == false {
                    ready = false
                    status = "Access denied"
                } else if inputs.veniceAccountAccessPermitted == true {
                    let diem = inputs.veniceAccountDIEMMicroUSD ?? 0
                    let usd = inputs.veniceAccountUSDMicroUSD ?? 0
                    let bundled = inputs.veniceAccountBundledMicroUSD ?? 0
                    if diem > 0 {
                        ready = true
                        status = "DIEM · \(Self.formatUSD(diem))"
                    } else if usd > 0 {
                        ready = true
                        status = "Account · \(Self.formatUSD(usd))"
                    } else if bundled > 0 {
                        ready = true
                        status = "Bundled · \(Self.formatUSD(bundled))"
                    } else if inputs.veniceAccountDIEMMicroUSD != nil
                        || inputs.veniceAccountUSDMicroUSD != nil
                        || inputs.veniceAccountBundledMicroUSD != nil
                    {
                        ready = false
                        status = "Account · $0.00"
                    } else {
                        ready = true
                        status = "Account ready"
                    }
                } else {
                    // Key is saved locally, but Cloak has not verified access with Venice yet.
                    ready = false
                    status = "Key saved"
                }
            } else if inputs.veniceCreditMicroUSD > 0 {
                ready = true
                status = "\(Self.formatUSD(inputs.veniceCreditMicroUSD)) credit"
            } else if inputs.veniceWalletMicroUSD > 0 {
                ready = true
                status = "\(Self.formatUSD(inputs.veniceWalletMicroUSD)) Base"
            } else {
                ready = false
                status = "Not funded"
            }
            rows.append(ProviderRow(
                id: .venice,
                name: ProviderID.venice.name,
                privacyTag: ProviderID.venice.privacyTag,
                statusText: status,
                isReady: ready
            ))
        }
        if allowZk {
            let ready: Bool
            let status: String
            if inputs.zkAPIReadFailed && combinedZkGwei == 0 {
                ready = false
                status = "Check failed"
            } else if inputs.zkAPIDepositClosed {
                ready = false
                status = "Deposit closed"
            } else if inputs.zkAPIDepositExpired {
                ready = false
                status = "Deposit expired"
            } else if inputs.zkAPIPrivateGwei > 0 {
                ready = true
                status = Self.formatETH(gwei: combinedZkGwei)
            } else if fundingGwei > 0 {
                ready = false
                status = "\(Self.formatETH(gwei: fundingGwei)) · deposit needed"
            } else {
                ready = false
                status = "Not funded"
            }
            rows.append(ProviderRow(
                id: .zkapi,
                name: ProviderID.zkapi.name,
                privacyTag: ProviderID.zkapi.privacyTag,
                statusText: status,
                isReady: ready
            ))
        }

        self.providers = rows
        self.readyProviderCount = rows.filter(\.isReady).count

        // Build per-chain rows matching the exact amounts summed into Total.
        var chainRows: [ChainRow] = []
        if inputs.profile == .privateCloud {
            chainRows.append(ChainRow(
                id: .arc,
                name: ChainID.arc.name,
                assetLabel: ChainID.arc.assetLabel,
                amountText: Self.formatUSD(arcTotal),
                hasBalance: arcTotal > 0
            ))
        }
        if allowToken {
            let baseDetail: String?
            if veniceTotal > 0 && surplusTotal > 0 {
                baseDetail = "\(Self.formatUSD(veniceTotal)) Venice · \(Self.formatUSD(surplusTotal)) Surplus"
            } else if inputs.veniceWalletMicroUSD > 0 && veniceWalletRailCredit > 0 {
                baseDetail = "\(Self.formatUSD(inputs.veniceWalletMicroUSD)) wallet · \(Self.formatUSD(veniceWalletRailCredit)) credit"
            } else {
                baseDetail = nil
            }
            chainRows.append(ChainRow(
                id: .base,
                name: ChainID.base.name,
                assetLabel: ChainID.base.assetLabel,
                amountText: Self.formatUSD(baseTotal),
                detailText: baseDetail,
                hasBalance: baseTotal > 0
            ))

            let tempoDetail: String?
            if inputs.boundlessWalletMicroUSD > 0 && inputs.boundlessDepositMicroUSD > 0 {
                tempoDetail = "\(Self.formatUSD(inputs.boundlessWalletMicroUSD)) wallet · \(Self.formatUSD(inputs.boundlessDepositMicroUSD)) deposit"
            } else {
                tempoDetail = nil
            }
            chainRows.append(ChainRow(
                id: .tempo,
                name: ChainID.tempo.name,
                assetLabel: ChainID.tempo.assetLabel,
                amountText: Self.formatUSD(boundlessTotal),
                detailText: tempoDetail,
                hasBalance: boundlessTotal > 0
            ))
        }
        if allowZk {
            let ethDetail: String?
            if fundingGwei > 0 && inputs.zkAPIPrivateGwei > 0 {
                ethDetail = "\(Self.formatETH(gwei: fundingGwei)) wallet · \(Self.formatETH(gwei: inputs.zkAPIPrivateGwei)) private"
            } else {
                ethDetail = nil
            }
            chainRows.append(ChainRow(
                id: .ethereum,
                name: ChainID.ethereum.name,
                assetLabel: ChainID.ethereum.assetLabel,
                amountText: Self.formatETH(gwei: combinedZkGwei),
                detailText: ethDetail,
                hasBalance: combinedZkGwei > 0
            ))
        }
        self.chains = chainRows
    }

    /// Formatted combined USD total (e.g. `"$14.20"`).
    public var formattedTotalUSD: String {
        Self.formatUSD(totalSpendableMicroUSD)
    }

    /// Compact menu-bar badge string when USD balance is positive (`"$14.20"`), nil when `$0.00`.
    public var menuBadge: String? {
        guard totalSpendableMicroUSD > 0 else { return nil }
        return formattedTotalUSD
    }

    /// Formatted zkAPI ETH balance when positive (e.g. `"0.0085 ETH"`), nil when zero.
    public var zkAPIETHText: String? {
        guard totalZkAPIGwei > 0 else { return nil }
        return Self.formatETH(gwei: totalZkAPIGwei)
    }

    /// Exact integer micro-USD formatter (`1_500_000` -> `"$1.50"`).
    /// Positive sub-cent dust (`1...4_999` micro-USD) renders `"<$0.01"` rather than `"$0.00"`.
    public static func formatUSD(_ microUSD: UInt64) -> String {
        if microUSD > 0 && microUSD < 5_000 {
            return "<$0.01"
        }
        let cents = (microUSD + 5_000) / 10_000
        let dollars = cents / 100
        let rem = cents % 100
        return String(format: "$%llu.%02llu", dollars, rem)
    }

    /// Formats gwei cleanly as ETH (`1_000_000_000` gwei = `1 ETH`).
    /// Positive sub-0.0001 ETH dust renders `"<0.0001 ETH"` rather than `"0.0000 ETH"`.
    public static func formatETH(gwei: UInt64) -> String {
        if gwei > 0 && gwei < 50_000 {
            return "<0.0001 ETH"
        }
        let eth = Double(gwei) / 1_000_000_000.0
        if eth >= 0.1 {
            return String(format: "%.3f ETH", eth)
        }
        return String(format: "%.4f ETH", eth)
    }

    /// Safely converts an arbitrary-precision decimal wei string into gwei using `UInt128`
    /// so balances >= 18.45 ETH (`UInt64.max` wei) never silently overflow to zero.
    public static func gwei(fromWeiString weiString: String?) -> UInt64 {
        guard let raw = weiString?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty,
              raw.utf8.allSatisfy({ (48...57).contains($0) }),
              let wei = UInt128(raw)
        else { return 0 }
        let gweiVal = wei / 1_000_000_000
        // Preserve visibility of positive sub-1-gwei wei dust as 1 gwei? No: keep exact integer gwei,
        // clamping only at UInt64.max (~18.4 billion ETH).
        return gweiVal > UInt128(UInt64.max) ? UInt64.max : UInt64(gweiVal)
    }

    /// Converts a floating USD amount into integer micro-USD safely.
    public static func microUSD(fromDollars usd: Double?) -> UInt64 {
        guard let usd, usd.isFinite, usd > 0 else { return 0 }
        return UInt64((usd * 1_000_000.0).rounded())
    }

    /// Converts a `Decimal` USD balance (e.g. Venice credit/API USD) into exact integer micro-USD.
    public static func microUSD(fromDecimal usd: Decimal?) -> UInt64 {
        guard let usd, usd > 0 else { return 0 }
        let scaled = NSDecimalNumber(decimal: usd * Decimal(1_000_000))
        let rounded = scaled.rounding(accordingToBehavior: nil)
        let value = rounded.int64Value
        return value > 0 ? UInt64(value) : 0
    }
}
