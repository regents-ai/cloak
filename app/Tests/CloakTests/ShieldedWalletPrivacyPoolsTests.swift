#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import CloakChat
import Foundation
import Testing

@Suite("Privacy Pools v2 Phase 1B — Dev-Gated Policy, Ceremony Pinning & Base PPRouter Parity")
struct ShieldedWalletPrivacyPoolsTests {

    @Test("Ceremony tier separates Sepolia 1.0.0 staging from Base/Ethereum 1.1.0 production")
    func ceremonyTierSplitMatchesLiveOnChainVerifiers() {
        #expect(PrivacyPoolsChainID.sepolia.ceremonyTier == .sepoliaStaging)
        #expect(PrivacyPoolsChainID.base.ceremonyTier == .production)
        #expect(PrivacyPoolsChainID.ethereum.ceremonyTier == .production)
        #expect(!PrivacyPoolsChainID.sepolia.isMainnet)
        #expect(PrivacyPoolsChainID.base.isMainnet)
        #expect(PrivacyPoolsChainID.ethereum.isMainnet)
    }

    @Test("Preflight policy enforces prewarm, ASP screening gate, explicit Ragequit, and mainnet lock")
    func preflightPolicyFailClosedInvariants() {
        // 1. Mainnet Base MUST fail closed by default until Gate 1 & Gate 2 sign-off.
        let mainnetLocked = PrivacyPoolsClientPolicy.evaluate(
            chain: .base,
            kind: .deposit,
            noteStatus: nil,
            artifactsPrewarmed: true,
            stateSynced: true,
            explicitUserRagequitInitiated: false
        )
        #expect(!mainnetLocked.isAllowed)
        #expect(mainnetLocked.blockCode == "pp_mainnet_locked")

        // 2. Un-prewarmed Sepolia prepare MUST fail closed.
        let unwarmed = PrivacyPoolsClientPolicy.evaluate(
            chain: .sepolia,
            kind: .deposit,
            noteStatus: nil,
            artifactsPrewarmed: false,
            stateSynced: true,
            explicitUserRagequitInitiated: false
        )
        #expect(!unwarmed.isAllowed)
        #expect(unwarmed.blockCode == "pp_prepare_prewarm_required")

        // 3. Spending an AspScreeningPending note privately MUST fail closed.
        let pendingSpend = PrivacyPoolsClientPolicy.evaluate(
            chain: .sepolia,
            kind: .relayedWithdraw,
            noteStatus: .aspScreeningPending,
            artifactsPrewarmed: true,
            stateSynced: true,
            explicitUserRagequitInitiated: false
        )
        #expect(!pendingSpend.isAllowed)
        #expect(pendingSpend.blockCode == "pp_note_asp_pending")

        // 4. Approved note relayed withdrawal is allowed on Sepolia with honest custody disclosure.
        let approvedSpend = PrivacyPoolsClientPolicy.evaluate(
            chain: .sepolia,
            kind: .relayedWithdraw,
            noteStatus: .aspApprovedSpendable,
            artifactsPrewarmed: true,
            stateSynced: true,
            explicitUserRagequitInitiated: false
        )
        #expect(approvedSpend.isAllowed)
        #expect(approvedSpend.requiredDisclosure == PrivacyPoolsDisclosure.custodySummary)

        // 5. Silent/implicit Ragequit MUST fail closed; explicit user-initiated Ragequit surfaces privacy warning.
        let implicitRagequit = PrivacyPoolsClientPolicy.evaluate(
            chain: .sepolia,
            kind: .ragequitPublicExit,
            noteStatus: .aspScreeningPending,
            artifactsPrewarmed: true,
            stateSynced: true,
            explicitUserRagequitInitiated: false
        )
        #expect(!implicitRagequit.isAllowed)
        #expect(implicitRagequit.blockCode == "pp_ragequit_explicit_required")

        let explicitRagequit = PrivacyPoolsClientPolicy.evaluate(
            chain: .sepolia,
            kind: .ragequitPublicExit,
            noteStatus: .aspScreeningPending,
            artifactsPrewarmed: true,
            stateSynced: true,
            explicitUserRagequitInitiated: true
        )
        #expect(explicitRagequit.isAllowed)
        #expect(explicitRagequit.requiredDisclosure?.contains("PUBLIC EXIT WARNING") == true)
    }

    @Test("Wire model decodes cloak-wallet privacyPoolsRoutes JSON for Base ppUSDC PPRouter")
    func wireModelDecodesBaseRoutesReply() throws {
        let json = """
        {
          "chainId": 8453,
          "chainName": "base",
          "ceremonyTier": "production",
          "poolVault": "0x0Eb42804BF897662aF851370eaeAdcDBEC1b97ed",
          "entrypoint": "0xca1e072236D231130059eeA6Bfceb7F4e9a1F0C3",
          "privacyPoolRelay": "0x01a8Fa4dbb60187aD8d3c3d08E7Fb8C14198A461",
          "swapsSupported": true,
          "ppRouterWithdrawSelector": "0x23b370bb",
          "ppRouterDepositSelector": "0xc63148e8"
        }
        """
        let decoded = try JSONDecoder().decode(PrivacyPoolsRoutesReply.self, from: Data(json.utf8))
        #expect(decoded.chainId == 8_453)
        #expect(decoded.ceremonyTier == .production)
        #expect(decoded.ppRouterWithdrawSelector == PrivacyPoolsDisclosure.basePpUsdcWithdrawSelector)
        #expect(decoded.ppRouterDepositSelector == PrivacyPoolsDisclosure.basePpUsdcDepositSelector)
    }
}
#endif
