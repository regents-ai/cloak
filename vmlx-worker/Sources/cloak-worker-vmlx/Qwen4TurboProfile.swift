import Foundation
import MLXLMCommon
import os

/// Verified Apple Silicon Metal & MTP runtime optimization profile for `cloak-worker-vmlx`.
///
/// `cloak-worker-vmlx` links upstream `osaurus-ai/vmlx-swift` (`52fdb628`), which exposes
/// runtime environment gates for fused Qwen4Exp Metal kernels and Native MTP verification.
/// Low-level `Vendor/mlx-swift-lm` CBv2 / Metal kernel patches verified in Yukon campaigns
/// (`clean-ple-candidate`, `seed2-wide`, `seed3-spec`) target Darkbloom's vendored
/// `mlx-swift-lm` fork and are tracked transparently in `yukonKernelPatches` below until
/// upstream `vmlx-swift` adopts matching CBv2 wide-window / PLEConv hooks.
enum Qwen4TurboProfile {
    struct OptimizationPatchStatus: Sendable, Equatable {
        let id: String
        let summary: String
        let activeInPinnedVmlxSwift: Bool
        let envFlag: String
    }

    static let yukonKernelPatches: [OptimizationPatchStatus] = [
        OptimizationPatchStatus(
            id: "clean-ple-candidate",
            summary: "PLEConv width>=2, ple.valueProj wide Q8 prep, wideNormLaunch cache",
            activeInPinnedVmlxSwift: false,
            envFlag: "DARKBLOOM_QWEN4_WIDE_PLE_VALUE"
        ),
        OptimizationPatchStatus(
            id: "seed2-wide",
            summary: "WideGroupFront SG=8/16 W>64 swizzle & HC up_p4s4 W=104 split",
            activeInPinnedVmlxSwift: false,
            envFlag: "DARKBLOOM_QWEN4_GF_TILED"
        ),
        OptimizationPatchStatus(
            id: "seed3-spec",
            summary: "Copy-seam MTP prime skip, query-free break replay, predictWideLeadWindow",
            activeInPinnedVmlxSwift: false,
            envFlag: "DARKBLOOM_QWEN4_MTP_PRIME_AHEAD"
        ),
    ]

    /// Verified `vmlx-swift` (`52fdb628`) Qwen4Exp Metal + Native MTP optimization flags applied
    /// prior to model container initialization (never overwriting explicit caller overrides).
    /// Note: qualification-only flags (`VMLX_QWEN4_GDN_QK_NORM`) and measured neutral/negative
    /// flags (`VMLX_DFLASH2_VERIFY_PREFETCH`) remain caller opt-in.
    static let qwen4RuntimeDefaults: [(key: String, value: String)] = [
        ("VMLX_QWEN4_HC_COMBINE_NORM", "1"),
        ("VMLX_QWEN4_EXP_FUSED_AFFINE_MOE", "1"),
        ("VMLX_GDN_FUSE_DECODE_INPUTS", "1"),
        ("VMLX_QSA_RAW_CAPACITY", "1"),
        ("VMLX_QWEN4_AR_ROTARY_REUSE", "1"),
        ("VMLX_QWEN4_EXP_EARLY_SUBMIT", "1"),
        ("VMLX_MTP_VERIFY_PREFETCH", "1"),
        ("VMLX_MTP_ALIGNED_HEAD_CACHE", "1"),
        ("VMLX_NATIVE_MTP_COPY", "1"),
    ]

    @discardableResult
    static func applyDefaultEnvironment(modelType: String?, modelName: String) -> [String] {
        let lowType = (modelType ?? "").lowercased()
        let lowName = modelName.lowercased()
        let isQwen4 = lowType == "qwen4_exp"
            || lowType == "qwen35"
            || lowType == "qwen35_moe"
            || lowName.contains("qwen4")
            || lowName.contains("qwen38-flash-next")
        guard isQwen4 else {
            return []
        }
        var applied: [String] = []
        for entry in qwen4RuntimeDefaults {
            if getenv(entry.key) == nil {
                setenv(entry.key, entry.value, 0)
                applied.append("\(entry.key)=\(entry.value)")
            }
        }
        return applied
    }

    /// Resolves a verified sibling `dflash2/` companion drafter for Qwen4-35B, Muse Glimmer 1.5,
    /// or compatible `vmlx-swift` checkpoints using `VMLXDFlash2DrafterInfo` compatibility checks.
    static func resolveCompanionDFlash2(
        modelDirectory: URL,
        configData: Data?,
        logger: Logger
    ) -> (strategy: DraftStrategy, label: String)? {
        let candidateDir = modelDirectory.appending(path: "dflash2", directoryHint: .isDirectory)
        guard FileManager.default.fileExists(atPath: candidateDir.path) else {
            return nil
        }
        guard let info = VMLXDFlash2DrafterInfo.read(at: candidateDir) else {
            logger.info("dflash2 directory present but metadata/safetensors incomplete; skipping")
            return nil
        }
        if let reason = info.mismatchReason(configData: configData) {
            logger.warning(
                "skipping incompatible dflash2 drafter: \(reason, privacy: .public)"
            )
            return nil
        }
        return (
            .dflash2(drafterPath: candidateDir, blockSize: info.blockSize),
            "dflash2(block=\(info.blockSize))"
        )
    }
}
