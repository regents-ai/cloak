import CloakChat
import Foundation
import Testing

@Suite("Cloak Firewall Simplification & Preset Invariants")
struct FirewallSimplificationTests {

    @Test("Fresh install defaults cleanly detect as Standard (never Custom)")
    func freshDefaultsDetectStandard() {
        #expect(FirewallLevel.detect(from: .freshDefaults) == .standard)
        #expect(FirewallLevel.customHighlights(from: .freshDefaults).isEmpty)
        #expect(!FirewallLevel.standard.mcpDefaultReadOnly)
        #expect(!FirewallLevel.strict.mcpDefaultReadOnly)
        #expect(FirewallLevel.paranoid.mcpDefaultReadOnly)
    }

    @Test("All 3 FirewallPresets round-trip deterministically across all 3 SecurityProfiles without ever widening access")
    func roundTripMatrixAndMonotonicity() {
        for startProfile in SecurityProfile.allCases {
            var base = FirewallSettingsSnapshot.freshDefaults
            base.securityProfile = startProfile

            for preset in FirewallPreset.allCases {
                let applied = FirewallLevel.applying(preset, to: base)
                let detected = FirewallLevel.detect(from: applied)
                #expect(detected.preset == preset, "Expected \(preset) for profile \(startProfile), got \(detected)")

                switch preset {
                case .standard, .strict:
                    // Must NEVER silently widen or narrow SecurityProfile
                    #expect(applied.securityProfile == startProfile)
                case .paranoid:
                    // Must tighten .privateCloud -> .anonCloud, and NEVER widen .localOnly
                    if startProfile == .privateCloud {
                        #expect(applied.securityProfile == .anonCloud)
                    } else {
                        #expect(applied.securityProfile == startProfile)
                    }
                    #expect(applied.clipboardSecretGuard)
                    #expect(applied.nearTor)
                    #expect(applied.nearRequireSignature)
                    #expect(applied.cover)
                    #expect(applied.tokenTor)
                    #expect(applied.rewriteMode == .automatic)
                }
            }
        }
    }

    @Test("Flipping any single underlying firewall rule switches detection to Custom with an explanation")
    func singleKnobDivergenceDetectsCustom() {
        let baseline = FirewallSettingsSnapshot.freshDefaults
        let mutations: [(String, (inout FirewallSettingsSnapshot) -> Void)] = [
            ("blockSecrets=false", { $0.blockSecrets = false }),
            ("tripwireHUD=false", { $0.tripwireHUD = false }),
            ("maskEntities=false", { $0.maskEntities = false }),
            ("degradedPII", { $0.neuralPIIFailurePolicyIsBlock = false }),
            ("spendGuard=false", { $0.spendGuardEnabled = false }),
            ("tokenTor=false", { $0.tokenTor = false }),
            ("cover=false", { $0.cover = false }),
            ("boundlessAttribution=true", { $0.boundlessAttribution = true }),
            ("rewrite=off", { $0.rewriteMode = .off }),
            ("nearTorOnly", { $0.nearTor = true }),
            ("nearSigOnly", { $0.nearRequireSignature = true }),
            ("clipboardOnInStandard", { $0.clipboardSecretGuard = true }),
        ]

        for (label, mutate) in mutations {
            var mutated = baseline
            mutate(&mutated)
            #expect(FirewallLevel.detect(from: mutated) == .custom, "Mutation '\(label)' must detect as .custom")
            #expect(!FirewallLevel.customHighlights(from: mutated).isEmpty, "Mutation '\(label)' must surface a plain-English highlight")
        }
    }

    @Test("Widening SecurityProfile back to Cloud allowed exits Paranoid honestly into Custom")
    func wideningFromParanoidExitsParanoid() {
        let paranoid = FirewallLevel.applying(.paranoid, to: .freshDefaults)
        #expect(paranoid.securityProfile == .anonCloud)
        #expect(FirewallLevel.detect(from: paranoid) == .paranoid)

        var widened = paranoid
        widened.securityProfile = .privateCloud
        #expect(FirewallLevel.detect(from: widened) == .custom)
        #expect(FirewallLevel.customHighlights(from: widened).contains("Clipboard Guard on"))
    }

    @Test("Resetting from maximally degraded Custom snapshot to Standard restores every safety floor")
    func resetRestoresSafetyFloor() {
        let broken = FirewallSettingsSnapshot(
            securityProfile: .privateCloud,
            blockSecrets: false,
            tripwireHUD: false,
            maskEntities: false,
            neuralPIIFailurePolicyIsBlock: false,
            spendGuardEnabled: false,
            rewriteMode: .off,
            tokenTor: false,
            nearTor: true,
            nearRequireSignature: false,
            cover: false,
            clipboardSecretGuard: true,
            boundlessAttribution: true
        )
        #expect(FirewallLevel.detect(from: broken) == .custom)
        #expect(FirewallLevel.customHighlights(from: broken).count >= 6)

        let restored = FirewallLevel.applying(.standard, to: broken)
        #expect(FirewallLevel.detect(from: restored) == .standard)
        #expect(restored.blockSecrets)
        #expect(restored.tripwireHUD)
        #expect(restored.maskEntities)
        #expect(restored.neuralPIIFailurePolicyIsBlock)
        #expect(restored.spendGuardEnabled)
        #expect(restored.tokenTor)
        #expect(restored.cover)
        #expect(!restored.boundlessAttribution)
    }
}
