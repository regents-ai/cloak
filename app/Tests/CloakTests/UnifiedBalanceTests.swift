import CloakChat
import Foundation
import Testing

@Suite("Unified Private Balance (#4)")
struct UnifiedBalanceTests {
    @Test("Aggregates Boundless, Venice, and Arc micro-USD accurately without float drift")
    func aggregatesUSDBalancesAccurately() {
        let summary = UnifiedBalanceSummary(inputs: .init(
            profile: .privateCloud,
            boundlessDepositMicroUSD: 4_250_000,   // $4.25
            boundlessWalletMicroUSD: 1_000_000,    // $1.00
            veniceCreditMicroUSD: 3_500_000,       // $3.50
            veniceWalletMicroUSD: 2_250_000,       // $2.25
            arcBridgeMicroUSD: 5_000_000,          // $5.00
            nearKeySaved: true,
            zkAPIPrivateGwei: 8_500_000            // 0.0085 ETH
        ))

        #expect(summary.totalSpendableMicroUSD == 16_000_000)
        #expect(summary.formattedTotalUSD == "$16.00")
        #expect(summary.menuBadge == "$16.00")
        #expect(summary.zkAPIETHText == "0.0085 ETH")
        #expect(summary.nearReady)
        #expect(summary.readyProviderCount == 4)
        #expect(!summary.isLowBalance)
        #expect(!summary.exceedsBetaGuidance)
        // Fixed order: Boundless, NEAR AI, Surplus, Venice, Anon Inference
        #expect(summary.providers.map(\.name) == ["Boundless", "NEAR AI", "Surplus", "Venice", "Anon Inference"])
        // Per-chain rows: Arc, Base, Tempo, Ethereum with exact amounts matching Total
        #expect(summary.chains.map(\.id) == [.arc, .base, .tempo, .ethereum])
        #expect(summary.chains.map(\.amountText) == ["$5.00", "$5.75", "$5.25", "0.0085 ETH"])
        #expect(summary.chains[1].detailText == "$2.25 wallet · $3.50 credit")
        #expect(summary.chains[2].detailText == "$1.00 wallet · $4.25 deposit")
        #expect(summary.chains.map(\.hasBalance) == [true, true, true, true])
    }

    @Test("Respects SecurityProfile boundaries strictly")
    func respectsSecurityProfiles() {
        let localOnly = UnifiedBalanceSummary(inputs: .init(
            profile: .localOnly,
            boundlessDepositMicroUSD: 10_000_000,
            veniceCreditMicroUSD: 10_000_000,
            nearKeySaved: true,
            zkAPIPrivateGwei: 5_000_000
        ))
        #expect(localOnly.totalSpendableMicroUSD == 0)
        #expect(localOnly.zkAPIETHText == nil)
        #expect(!localOnly.nearReady)
        #expect(localOnly.providers.isEmpty)
        #expect(localOnly.chains.isEmpty)

        let zkOnly = UnifiedBalanceSummary(inputs: .init(
            profile: .anonCloud,
            boundlessDepositMicroUSD: 10_000_000,
            veniceCreditMicroUSD: 10_000_000,
            nearKeySaved: true,
            zkAPIPrivateGwei: 12_000_000
        ))
        #expect(zkOnly.totalSpendableMicroUSD == 0)
        #expect(zkOnly.zkAPIETHText == "0.0120 ETH")
        #expect(!zkOnly.nearReady)
        #expect(zkOnly.providers.map(\.id) == [.zkapi])
        #expect(zkOnly.chains.map(\.id) == [.ethereum])
        #expect(zkOnly.chains.first?.amountText == "0.0120 ETH")
    }

    @Test("Flags low balance (<$1) and beta balance guidance (>$50)")
    func flagsLowAndHighThresholds() {
        let low = UnifiedBalanceSummary(inputs: .init(profile: .privateCloud, boundlessDepositMicroUSD: 450_000))
        #expect(low.formattedTotalUSD == "$0.45")
        #expect(low.isLowBalance)
        #expect(!low.exceedsBetaGuidance)

        let high = UnifiedBalanceSummary(inputs: .init(profile: .privateCloud, veniceWalletMicroUSD: 75_000_000))
        #expect(high.formattedTotalUSD == "$75.00")
        #expect(!high.isLowBalance)
        #expect(high.exceedsBetaGuidance)
    }

    @Test("C13: Parses >= 18.45 ETH wei strings via UInt128 without silently zeroing and formats positive dust honestly")
    func parsesLargeEthWeiWithoutOverflowAndFormatsDust() {
        // 25 ETH = 25_000_000_000_000_000_000 wei (> UInt64.max ≈ 18.4467 ETH).
        let gwei = UnifiedBalanceSummary.gwei(fromWeiString: "25000000000000000000")
        #expect(gwei == 25_000_000_000)

        let whale = UnifiedBalanceSummary(inputs: .init(
            profile: .anonCloud,
            zkAPIPrivateGwei: 1_500_000_000, // 1.5 ETH
            zkAPIFundingGwei: gwei           // 25.0 ETH
        ))
        #expect(whale.totalZkAPIGwei == 26_500_000_000)
        #expect(whale.zkAPIETHText == "26.500 ETH")

        // Positive sub-cent USD and sub-0.0001 ETH dust never silently display $0.00 or 0.0000 ETH.
        #expect(UnifiedBalanceSummary.formatUSD(1) == "<$0.01")
        #expect(UnifiedBalanceSummary.formatUSD(4_999) == "<$0.01")
        #expect(UnifiedBalanceSummary.formatUSD(0) == "$0.00")
        #expect(UnifiedBalanceSummary.formatETH(gwei: 1) == "<0.0001 ETH")
        #expect(UnifiedBalanceSummary.formatETH(gwei: 0) == "0.0000 ETH")
    }
}
