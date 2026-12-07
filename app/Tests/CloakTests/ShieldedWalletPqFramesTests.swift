#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import CloakChat
import Foundation
import Testing

@Suite("Experimental PQ LeanSPHINCS + EIP-8141 Frames — Dev-Gated Complete-Intent Review & Policy")
struct ShieldedWalletPqFramesTests {

    private func samplePlan(
        chainId: UInt64 = PqFramesDisclosure.pinnedDaisugiChainId,
        profile: PqFramesProfile = .daisugiDemo,
        protocolVersion: UInt32 = PqFramesDisclosure.pinnedProtocolVersion,
        includesFirstUseDeployment: Bool = true,
        atomicBatch: Bool = true
    ) -> PqFramesIntentReviewModel {
        var frames: [PqFramesFrameSummary] = [
            PqFramesFrameSummary(
                index: 0,
                mode: .proof,
                flags: 0,
                target: "0x6965C62Ad830067492f1b5528AAeF376a4AC4f76",
                valueWei: "0",
                calldataBytes: 7_804,
                selectorHex: nil,
                label: "LeanSPHINCS PROOF frame (7,740B signature)"
            ),
        ]
        if includesFirstUseDeployment {
            frames.append(
                PqFramesFrameSummary(
                    index: frames.count,
                    mode: .default,
                    flags: 0,
                    target: "0x605C0B9e96313679805deF28e5CBDf11Bc6d7579",
                    valueWei: "0",
                    calldataBytes: 68,
                    selectorHex: "0x8c279299",
                    label: "First-use smart-account CREATE2 deployment"
                )
            )
        }
        frames.append(
            PqFramesFrameSummary(
                index: frames.count,
                mode: .verify,
                flags: 3,
                target: "0x1111111111111111111111111111111111111111",
                valueWei: "0",
                calldataBytes: 19,
                selectorHex: nil,
                label: "Verify LeanSPHINCS approval & self-paid fees"
            )
        )
        frames.append(
            PqFramesFrameSummary(
                index: frames.count,
                mode: .sender,
                flags: atomicBatch ? 4 : 0,
                target: "0x2222222222222222222222222222222222222222",
                valueWei: "0",
                calldataBytes: 68,
                selectorHex: "0x095ea7b3",
                label: "Approve token spend"
            )
        )
        frames.append(
            PqFramesFrameSummary(
                index: frames.count,
                mode: .sender,
                flags: 0,
                target: "0x3333333333333333333333333333333333333333",
                valueWei: "100000",
                calldataBytes: 4,
                selectorHex: "0x38ed1739",
                label: "Execute batched contract call"
            )
        )
        return PqFramesIntentReviewModel(
            opId: "op_swift_review_1",
            chainId: chainId,
            framesProfile: profile,
            protocolVersion: protocolVersion,
            routingAddress: "0x1111111111111111111111111111111111111111",
            authorizedPqPubkeyHex: "0x" + String(repeating: "ab", count: 32),
            authorizedPqPubkeyFingerprint: String(repeating: "cd", count: 32),
            accountDeployed: !includesFirstUseDeployment,
            includesFirstUseDeployment: includesFirstUseDeployment,
            nonce: 0,
            atomicBatch: atomicBatch,
            feePayer: "0x1111111111111111111111111111111111111111",
            maxFeePerGasWei: 1_100_000_000,
            maxPriorityFeePerGasWei: 100_000_000,
            estimatedFeeCeilingWei: 1_815_000_000_000_000,
            frameSummaries: frames,
            sigHashHex: "0x" + String(repeating: "12", count: 32),
            approvedIntentSha256: String(repeating: "ef", count: 32),
            honestLabel: PqFramesDisclosure.honestSecurityLabel
        )
    }

    @Test("Native Frames fails closed on Mainnet, Base, and Sepolia and mismatched PROTOCOL_VERSION")
    func capabilityAndVersionFailClosedGuards() {
        for blockedChain in [UInt64(1), 8_453, 11_155_111] {
            let plan = samplePlan(chainId: blockedChain)
            let decision = PqFramesClientPolicy.evaluatePlanForSigning(
                plan: plan,
                ownerAuthenticated: true,
                reviewedIntentSha256: plan.approvedIntentSha256,
                reviewedSenderFrameCount: plan.senderFrames.count
            )
            #expect(!decision.isAllowed)
            #expect(decision.blockCode == "frames_profile_not_activated")
        }

        let wrongVer = samplePlan(protocolVersion: 4)
        let verDecision = PqFramesClientPolicy.evaluatePlanForSigning(
            plan: wrongVer,
            ownerAuthenticated: true,
            reviewedIntentSha256: wrongVer.approvedIntentSha256,
            reviewedSenderFrameCount: wrongVer.senderFrames.count
        )
        #expect(!verDecision.isAllowed)
        #expect(verDecision.blockCode == "pq_signer_protocol_mismatch")
    }

    @Test("Complete-intent review blocks missing auth, partial sender review, and altered intent SHA-256")
    func completeIntentReviewAndHonestDisclosures() {
        let plan = samplePlan(includesFirstUseDeployment: true, atomicBatch: true)

        // Missing owner authentication -> blocked.
        let unauth = PqFramesClientPolicy.evaluatePlanForSigning(
            plan: plan,
            ownerAuthenticated: false,
            reviewedIntentSha256: plan.approvedIntentSha256,
            reviewedSenderFrameCount: plan.senderFrames.count
        )
        #expect(!unauth.isAllowed)
        #expect(unauth.blockCode == "frames_owner_auth_required")

        // Only 1 of 2 sender frames reviewed -> blocked.
        let partialReview = PqFramesClientPolicy.evaluatePlanForSigning(
            plan: plan,
            ownerAuthenticated: true,
            reviewedIntentSha256: plan.approvedIntentSha256,
            reviewedSenderFrameCount: 1
        )
        #expect(!partialReview.isAllowed)
        #expect(partialReview.blockCode == "frames_incomplete_intent_review")

        // Altered intent digest -> blocked.
        let drifted = PqFramesClientPolicy.evaluatePlanForSigning(
            plan: plan,
            ownerAuthenticated: true,
            reviewedIntentSha256: String(repeating: "00", count: 32),
            reviewedSenderFrameCount: plan.senderFrames.count
        )
        #expect(!drifted.isAllowed)
        #expect(drifted.blockCode == "pq_intent_changed_review_required")

        // Complete reviewed intent on Daisugi -> allowed with honest devnet, atomic, and deploy disclosures.
        let ok = PqFramesClientPolicy.evaluatePlanForSigning(
            plan: plan,
            ownerAuthenticated: true,
            reviewedIntentSha256: plan.approvedIntentSha256,
            reviewedSenderFrameCount: plan.senderFrames.count
        )
        #expect(ok.isAllowed)
        #expect(ok.disclosures.contains(PqFramesDisclosure.honestSecurityLabel))
        #expect(ok.disclosures.contains(PqFramesDisclosure.atomicBatchNotice))
        #expect(ok.disclosures.contains(PqFramesDisclosure.firstUseDeploymentNotice))
    }

    @Test("Per-frame receipt summary never reports partial revert as clean success")
    func perFrameReceiptSummaryDistinguishesPartialRevert() {
        let allOk = PqFramesClientPolicy.summarizeReceipts([.succeeded, .succeeded, .succeeded])
        #expect(allOk == .allSucceeded(frameCount: 3))
        #expect(allOk?.isCleanSuccess == true)

        let partial = PqFramesClientPolicy.summarizeReceipts([
            .succeeded,
            .succeeded,
            .reverted,
            .skippedAtomicBatch,
        ])
        #expect(
            partial == .partialRevert(
                succeededIndices: [0, 1],
                revertedIndices: [2],
                skippedIndices: [3]
            )
        )
        #expect(partial?.isCleanSuccess == false)
        #expect(partial?.userFacingStatusLine.contains("PARTIAL REVERT") == true)

        let allFail = PqFramesClientPolicy.summarizeReceipts([.reverted, .skippedAtomicBatch])
        #expect(allFail == .allFailed(revertedIndices: [0], skippedIndices: [1]))
        #expect(allFail?.isCleanSuccess == false)
    }

    @Test("Wire model decodes cloak-wallet pqFramesCapabilities JSON")
    func wireModelDecodesCapabilitiesReply() throws {
        let json = """
        {
          "chainId": 701563864,
          "nativeFrames": true,
          "allowedFramesProfiles": ["daisugi_demo"],
          "protocolVersion": 5,
          "signatureBytes": 7740,
          "publicKeyBytes": 32,
          "atomicBatching": true,
          "firstUseDeployment": true,
          "sponsorship": false,
          "poolCompatibility": false,
          "honestLabel": "Experimental post-quantum account signing (disposable software-held devnet keys)"
        }
        """
        let decoded = try JSONDecoder().decode(PqFramesCapabilitiesReply.self, from: Data(json.utf8))
        #expect(decoded.chainId == PqFramesDisclosure.pinnedDaisugiChainId)
        #expect(decoded.nativeFrames)
        #expect(decoded.allowedFramesProfiles == [.daisugiDemo])
        #expect(decoded.protocolVersion == PqFramesDisclosure.pinnedProtocolVersion)
        #expect(decoded.signatureBytes == PqFramesDisclosure.pinnedSignatureBytes)
        #expect(decoded.honestLabel == PqFramesDisclosure.honestSecurityLabel)
    }
}
#endif
