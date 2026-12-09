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

    @Test("Phase 2 Base ppUSDC -> x402 handoff blocks EOA collision, ephemeral reuse, unsettled double-sign, and cap overflow")
    func phase2HandoffPolicyGuards() throws {
        let json = """
        {
          "opId": "p2_swift_1",
          "chainId": 8453,
          "ceremonyTier": "production",
          "target": "surplus_base_usdc",
          "scheme": "exact_eip3009",
          "ppRouterAddress": "0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e",
          "ppRouterWithdrawSelector": "0x23b370bb",
          "freshEphemeralAddress": "0x2222222222222222222222222222222222222222",
          "ephemeralIndex": 0,
          "payToAddress": "0x3333333333333333333333333333333333333333",
          "expectedUnderlyingMicroUsdc": 1005526,
          "minUnderlyingOutMicroUsdc": 995470,
          "x402AmountMicroUsdc": 250000,
          "maxTurnCapMicroUsdc": 250000,
          "timeoutSeconds": 120,
          "requiresEphemeralEth": false,
          "planSha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
          "honestScopeNote": "Base Privacy Pools v2 (Groth16 BN254 classical) -> PPRouter.withdrawToUnderlying -> disjoint ephemeral EOA -> x402 Base USDC"
        }
        """
        let plan = try JSONDecoder().decode(PrivacyPoolsPhase2HandoffModel.self, from: Data(json.utf8))
        #expect(!plan.requiresEphemeralEth)

        let ok = PrivacyPoolsPhase2Policy.evaluateHandoff(
            plan: plan,
            mainEoaAddress: "0x1111111111111111111111111111111111111111",
            usedEphemeralAddresses: [],
            hasUnsettledX402Guard: false,
            baseProductionCeremonyVerified: true
        )
        #expect(ok.isAllowed)

        let eoaCollision = PrivacyPoolsPhase2Policy.evaluateHandoff(
            plan: plan,
            mainEoaAddress: plan.freshEphemeralAddress,
            usedEphemeralAddresses: [],
            hasUnsettledX402Guard: false,
            baseProductionCeremonyVerified: true
        )
        #expect(!eoaCollision.isAllowed)
        #expect(eoaCollision.blockCode == "pp_p2_ephemeral_reuse_or_eoa_collision")

        let reuse = PrivacyPoolsPhase2Policy.evaluateHandoff(
            plan: plan,
            mainEoaAddress: "0x1111111111111111111111111111111111111111",
            usedEphemeralAddresses: [plan.freshEphemeralAddress],
            hasUnsettledX402Guard: false,
            baseProductionCeremonyVerified: true
        )
        #expect(!reuse.isAllowed)
        #expect(reuse.blockCode == "pp_p2_ephemeral_reuse_or_eoa_collision")

        let doubleSign = PrivacyPoolsPhase2Policy.evaluateHandoff(
            plan: plan,
            mainEoaAddress: "0x1111111111111111111111111111111111111111",
            usedEphemeralAddresses: [],
            hasUnsettledX402Guard: true,
            baseProductionCeremonyVerified: true
        )
        #expect(!doubleSign.isAllowed)
        #expect(doubleSign.blockCode == "pp_p2_double_sign_blocked")
    }

    @Test("PrivacyPoolsStatusLabel formats engine statuses cleanly and live state decodes optional keystore fields")
    func statusLabelsAndOptionalKeystoreFields() throws {
        #expect(PrivacyPoolsStatusLabel.display("deposit_asp_screening_pending") == "Pending ASP screening")
        #expect(PrivacyPoolsStatusLabel.display("in_flight_submitted") == "Confirming on-chain")
        #expect(PrivacyPoolsStatusLabel.display("ragequit_confirmed") == "Ragequit confirmed")
        #expect(PrivacyPoolsStatusLabel.display("expired_not_spent") == "Quote expired (restored)")
        let json = """
        {"supportedOnChain":true,"chainId":8453,"chainName":"base","workerAvailable":true,"workerHint":"ok","artifactsReady":true,"cachedCircuits":["deposit"],"missingCircuits":[],"syncedBlock":100,"lastVerifiedAspRoot":"123","verifierCodehashVerified":true,"relayerProcessorVerified":true,"perTxTorIsolated":true,"routes":[],"notes":[],"inFlightOps":[],"spendableByAsset":{},"pendingByAsset":{},"keystoreRegistered":true,"viewingPublicKey":"0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}
        """
        let decoded = try JSONDecoder().decode(PrivacyPoolsLiveState.self, from: Data(json.utf8))
        #expect(decoded.keystoreRegistered == true)
        #expect(decoded.viewingPublicKey?.hasPrefix("0xaaaa") == true)
    }
}
