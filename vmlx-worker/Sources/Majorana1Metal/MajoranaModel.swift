import Foundation
import MLX

// MARK: - Config & Mode

public enum MajoranaAttentionMode: String, Sendable {
    /// Keep all 144 attention projections in `v1_400` packed trellis (`~5.62 GB` active GPU RAM).
    case purePacked = "pure-packed"
    /// GPU-decode attention on load (<0.2s) and quantize losslessly to MLX `q8` (`~5.98 GB` active GPU RAM, ~2× faster decode).
    case hybridQ8 = "hybrid-q8"
}

public enum MajoranaMemoryMode: String, Sendable {
    /// Keep all 24 MoE layers in unified GPU RAM (`~5.62–5.98 GB` active GPU RAM — optimal for 12–16 GB+ Macs).
    case allInRAM = "all-in-ram"
    /// Keep the 12 looped core layers (`L06..17`, visited 3×/token) hot in GPU RAM while streaming the 12 outer layers
    /// (`L00..05`, `L18..23`, visited 1×/token) on demand from zero-copy mmap NVMe (`~3.45–3.80 GB` active GPU RAM — targets 8 GB+ iPhones).
    case flashSplitOuter = "flash-split-outer"
}

public struct MajoranaTextConfig: Decodable, Sendable {
    public struct LoopConfig: Decodable, Sendable {
        public let coreStart: Int
        public let coreEnd: Int
        public let numPasses: Int
        public let gateRank: Int
        enum CodingKeys: String, CodingKey {
            case coreStart = "core_start", coreEnd = "core_end", numPasses = "num_passes", gateRank = "gate_rank"
        }
    }

    public let hiddenSize: Int
    public let numHiddenLayers: Int
    public let vocabSize: Int
    public let unpaddedVocabSize: Int
    public let numAttentionHeads: Int
    public let numKeyValueHeads: Int
    public let headDim: Int
    public let dRel: Int
    public let relExtent: Int
    public let logScalingNFloor: Int
    public let logScalingAlpha: Float
    public let rmsNormEps: Float
    public let qkL2ClipThreshold: Float
    public let relL2ClipThreshold: Float
    public let localLayerIds: Set<Int>
    public let sconvKernelSize: Int
    public let finalLogitSoftcapping: Float
    public let slidingWindowSize: Int
    public let nLayersPerAttnResBlock: Int
    public let nRoutedExperts: Int
    public let numExpertsPerTok: Int
    public let intermediateSize: Int
    public let mlpGateSoftcap: Float
    public let mlpUpSoftcap: Float
    public let routeScale: Float
    public let loopConfig: LoopConfig

    public var totalVisits: Int {
        numHiddenLayers + (loopConfig.numPasses - 1) * (loopConfig.coreEnd - loopConfig.coreStart)
    }

    enum CodingKeys: String, CodingKey {
        case hiddenSize = "hidden_size", numHiddenLayers = "num_hidden_layers"
        case vocabSize = "vocab_size", unpaddedVocabSize = "unpadded_vocab_size"
        case numAttentionHeads = "num_attention_heads", numKeyValueHeads = "num_key_value_heads"
        case headDim = "head_dim", dRel = "d_rel", relExtent = "rel_extent"
        case logScalingNFloor = "log_scaling_n_floor", logScalingAlpha = "log_scaling_alpha"
        case rmsNormEps = "rms_norm_eps", qkL2ClipThreshold = "qk_l2_clip_threshold"
        case relL2ClipThreshold = "rel_l2_clip_threshold", localLayerIds = "local_layer_ids"
        case sconvKernelSize = "sconv_kernel_size", finalLogitSoftcapping = "final_logit_softcapping"
        case slidingWindowSize = "sliding_window_size", nLayersPerAttnResBlock = "n_layers_per_attn_res_block"
        case nRoutedExperts = "n_routed_experts", numExpertsPerTok = "num_experts_per_tok"
        case intermediateSize = "intermediate_size", mlpGateSoftcap = "mlp_gate_softcap"
        case mlpUpSoftcap = "mlp_up_softcap", routeScale = "route_scale", loopConfig = "loop_config"
    }

    private struct Root: Decodable { let text_config: MajoranaTextConfig }

    public static func load(from url: URL) throws -> MajoranaTextConfig {
        try JSONDecoder().decode(Root.self, from: Data(contentsOf: url)).text_config
    }
}

// MARK: - Codebooks (4.19 MB v4 + 1 KB v1 SRAM seeds)

public final class MajoranaCodebooks {
    public static let v4Order = ["v4_050", "v4_075", "v4_100", "v4_125", "v4_150", "v4_175", "v4_225", "v4_250"]
    public static let v4TBits: [String: UInt32] = [
        "v4_050": 2, "v4_075": 3, "v4_100": 4, "v4_125": 5,
        "v4_150": 6, "v4_175": 7, "v4_225": 9, "v4_250": 10,
    ]
    public static let v1TBits: [String: UInt32] = ["v1_100": 1, "v1_200": 2, "v1_300": 3, "v1_400": 4]

    public let v4Luts: MLXArray       // [8, 65536, 4] float16
    public let v1ETFull: MLXArray     // [4, 128] float16
    public let v1STFull: MLXArray     // [4, 128] float16
    public let v1SHostLUTs: [[Float]] // [k=1..4] -> 65,536 floats for zero-GPU-RAM mmap embed

    public init(weightsDirectory: URL) throws {
        let fh = try SafetensorsFile(url: weightsDirectory.appending(path: "packed/experts/codebook.safetensors"))
        var v4Parts: [MLXArray] = []
        v4Parts.reserveCapacity(Self.v4Order.count)
        for code in Self.v4Order {
            let key = "v4." + code.dropFirst(3)
            v4Parts.append(try fh.readMLXArray(key))
        }
        v4Luts = stacked(v4Parts, axis: 0)

        var v1EFlat: [Float16] = []
        var v1SFlat: [Float16] = []
        var hostLUTs: [[Float]] = [[]] // 1-indexed
        v1EFlat.reserveCapacity(512)
        v1SFlat.reserveCapacity(512)
        for k in 1 ... 4 {
            let eBytes = try fh.readBytes("v1.e.k\(k)")
            let sBytes = try fh.readBytes("v1.s.k\(k)")
            v1EFlat.append(contentsOf: MajoranaBitCodec.decodeE2M5TFullPadded(eBytes))
            v1SFlat.append(contentsOf: MajoranaBitCodec.decodeE2M5TFullPadded(sBytes))
            hostLUTs.append(MajoranaBitCodec.buildV1HostLUT(tlo: sBytes, k: k))
        }
        v1ETFull = MLXArray(v1EFlat, [4, 128])
        v1STFull = MLXArray(v1SFlat, [4, 128])
        v1SHostLUTs = hostLUTs
        eval(v4Luts, v1ETFull, v1STFull)
    }
}

// MARK: - Zero-GPU-RAM Mmap Packed Embedding (`embed.safetensors`, 115.9 MB mmap)

public final class MajoranaMmapEmbed {
    private let file: SafetensorsFile
    private let rowFormat: [UInt8]
    private let rowScale: [Float]
    private let rowRank: [Int32]
    private let pkOffsets: [Int] // 1-indexed by K=1..4
    private let signsE: MLXArray
    private let dct9: [Float]
    private let lutsHost: [[Float]]
    private let embedNormW: MLXArray
    private let eps: Float

    public init(weightsDirectory: URL, codebooks: MajoranaCodebooks, embedNormW: MLXArray, eps: Float) throws {
        let fh = try SafetensorsFile(url: weightsDirectory.appending(path: "packed/ne/embed.safetensors"))
        self.file = fh
        let rf = try fh.readBytes("row_format")
        self.rowFormat = rf
        self.rowScale = try fh.readFloats("row_scale")
        let signsHost = MajoranaBitCodec.unpackSigns(try fh.readBytes("signs_bits"), rows: 1, dim: 2304)
        self.signsE = MLXArray(signsHost, [1, 2304])
        self.dct9 = MajoranaBitCodec.buildDCT9()
        self.lutsHost = codebooks.v1SHostLUTs
        self.embedNormW = embedNormW.asType(.float32)
        self.eps = eps

        var ranks = [Int32](repeating: 0, count: rf.count)
        var counts = [Int32](repeating: 0, count: 5)
        for tid in 0 ..< rf.count {
            let k = Int(rf[tid])
            ranks[tid] = counts[k]
            counts[k] += 1
        }
        self.rowRank = ranks

        var offs = [Int](repeating: 0, count: 5)
        for k in 1 ... 4 {
            offs[k] = try fh.info(for: "pk.k\(k)").byteStart
        }
        self.pkOffsets = offs
        eval(self.signsE, self.embedNormW)
    }

    /// Decodes raw unnormalized embedding rows `[T, 2304]` directly from mmap'd `embed.safetensors`.
    public func decodeRawRows(_ tokenIds: [Int]) -> MLXArray {
        let T = tokenIds.count
        var yOut = [Float](repeating: 0, count: T * 2304)

        file.data.withUnsafeBytes { raw in
            guard let basePtr = raw.baseAddress else { return }
            var hatRot = [Float](repeating: 0, count: 9 * 256)
            for (t, tid) in tokenIds.enumerated() {
                let k = Int(rowFormat[tid])
                let rank = Int(rowRank[tid])
                let scale = rowScale[tid]
                let lut = lutsHost[k]
                let wordsPerBlock = k * 16 // 16, 32, 48, 64 uint16s per 256-step block
                let rowByteBase = pkOffsets[k] + rank * 9 * wordsPerBlock * 2

                for blk in 0 ..< 9 {
                    let blkPtr = basePtr.advanced(by: rowByteBase + blk * wordsPerBlock * 2)
                        .assumingMemoryBound(to: UInt16.self)
                    let dstBlk = blk * 256
                    for s in 0 ..< 256 {
                        let b = s * k
                        let wi = b >> 4
                        let bo = b & 15
                        let w0 = UInt32(UInt16(littleEndian: blkPtr[wi]))
                        let w1 = UInt32(UInt16(littleEndian: blkPtr[(wi + 1 == wordsPerBlock) ? 0 : (wi + 1)]))
                        let st = Int((((w0 << 16) | w1) >> (16 - bo)) & 0xFFFF)
                        hatRot[dstBlk + s] = lut[st] * scale
                    }
                }
                // Apply 9x9 DCT-II across the 9 blocks of 256
                let outBase = t * 2304
                for j in 0 ..< 9 {
                    let dstJ = outBase + j * 256
                    for d in 0 ..< 256 {
                        var sum: Float = 0
                        for i in 0 ..< 9 {
                            sum += dct9[i * 9 + j] * hatRot[i * 256 + d]
                        }
                        yOut[dstJ + d] = sum
                    }
                }
            }
        }
        let ym = MajoranaKernels.rotBlock(MLXArray(yOut, [T, 2304]), block: 256) * signsE
        return ym
    }

    public func callAsFunction(_ tokenIds: [Int]) -> MLXArray {
        let ym = decodeRawRows(tokenIds)
        let rms = sqrt(mean(ym * ym, axis: -1, keepDims: true) + eps)
        return (ym / rms * embedNormW).reshaped(1, tokenIds.count, 2304)
    }
}

// MARK: - Single-Launch Unified Packed LM Head (`unembed.safetensors`, 145.5 MB GPU RAM)

public final class MajoranaUnifiedLMHead {
    private let rotBlk: Int
    private let signsH: MLXArray      // [2304] float16
    private let activeOrder: MLXArray // [200000] int32
    private let svF16: MLXArray       // [200000] float16
    private let hgsU8: MLXArray       // [200058, 9] uint8
    private let hgsLo: MLXArray       // [200058] float16
    private let hgsHi: MLXArray       // [200058] float16
    private let chatW: MLXArray       // [58, 2304] float16
    private let pkSlab: MLXArray      // flat uint16 across all 12,500 groups (K=2,3,4)
    private let colGammas: MLXArray   // [3, 144] float16 (K=2,3,4)
    private let groupDesc: MLXArray   // [12500 * 3] uint32: [off_lo, off_hi, K]
    private let nGroups: Int
    private let softcap: Float

    public init(weightsDirectory: URL, softcap: Float) throws {
        self.softcap = softcap
        let fh = try SafetensorsFile(url: weightsDirectory.appending(path: "packed/head/unembed.safetensors"))
        self.rotBlk = Int(try fh.metadataString("rot_blk")) ?? 256

        let signsHost = MajoranaBitCodec.unpackSigns(try fh.readBytes("signs_bits"), rows: 1, dim: 2304)
        self.signsH = MLXArray(signsHost.map(Float16.init), [2304])
        self.activeOrder = try fh.readMLXArray("active_order")
        self.svF16 = try fh.readMLXArray("sv_f16")
        self.hgsU8 = try fh.readMLXArray("hgs_u8")
        self.hgsLo = try fh.readMLXArray("hgs_lo")
        self.hgsHi = try fh.readMLXArray("hgs_hi")
        let chatF16 = try fh.readFloat16s("chat_bf16")
        self.chatW = MLXArray(chatF16, [58, 2304])

        let kGrp = try fh.readBytes("k_grp")
        self.nGroups = kGrp.count

        // Load pk.k2, pk.k3, pk.k4 and col_gammas.k2..k4 into ONE flat uint16 slab + group descriptor!
        var cgAll: [Float16] = []
        cgAll.reserveCapacity(432)
        var pkParts: [Int: [UInt16]] = [:]
        var pkTotals = [Int: Int]()
        for k in 2 ... 4 {
            cgAll.append(contentsOf: try fh.readFloat16s("col_gammas.k\(k)"))
            let u16 = try fh.readUInt16s("pk.k\(k)")
            pkParts[k] = u16
            pkTotals[k] = u16.count
        }
        let totalU16 = (pkTotals[2] ?? 0) + (pkTotals[3] ?? 0) + (pkTotals[4] ?? 0)
        var slab = [UInt16]()
        slab.reserveCapacity(totalU16)
        var baseOffsetByK = [Int: UInt64]()
        for k in 2 ... 4 {
            baseOffsetByK[k] = UInt64(slab.count)
            slab.append(contentsOf: pkParts[k]!)
        }
        pkParts.removeAll()

        var rankByK = [Int: UInt64](uniqueKeysWithValues: [(2, 0), (3, 0), (4, 0)])
        var desc = [UInt32](repeating: 0, count: nGroups * 3)
        for gi in 0 ..< nGroups {
            let k = Int(kGrp[gi])
            let wpt = UInt64(k * 16)
            let off = baseOffsetByK[k]! + rankByK[k]! * 144 * wpt
            rankByK[k]! += 1
            desc[gi * 3 + 0] = UInt32(off & 0xFFFF_FFFF)
            desc[gi * 3 + 1] = UInt32((off >> 32) & 0xFFFF_FFFF)
            desc[gi * 3 + 2] = UInt32(k)
        }

        self.pkSlab = MLXArray(slab, [slab.count])
        self.colGammas = MLXArray(cgAll, [432])
        self.groupDesc = MLXArray(desc, [desc.count])
        eval(signsH, activeOrder, svF16, hgsU8, hgsLo, hgsHi, chatW, pkSlab, colGammas, groupDesc)
    }

    public func callAsFunction(_ hLast: MLXArray, codebooks: MajoranaCodebooks) -> MLXArray {
        let xRot = MajoranaKernels.rotBlock(hLast.asType(.float32) * signsH.asType(.float32), block: rotBlk)
        let baseLogits = MajoranaKernels.lmHeadUnified(
            xRot: xRot, pkSlab: pkSlab, colGammas: colGammas, groupDesc: groupDesc,
            activeOrder: activeOrder, svF16: svF16, hgsU8: hgsU8, hgsLo: hgsLo, hgsHi: hgsHi,
            v1STFull: codebooks.v1STFull, nGroups: nGroups, vocabBase: 200_000
        )
        let chatLogits = matmul(chatW.asType(.float32), hLast.asType(.float32))
        let full = concatenated([baseLogits, chatLogits], axis: 0)
        return tanh(full / softcap) * softcap
    }
}

// MARK: - Attention Linear (Pure Packed v1_400 OR GPU-Decoded Lossless MLX q8)

public final class MajoranaAttnLinear {
    private enum Storage {
        case packed(
            trellis: MLXArray, wg: MLXArray, gmap: MLXArray, desc: MLXArray,
            inSc: MLXArray, outSc: MLXArray, rotIn: Int, rotOut: Int, waveStride: Int
        )
        case quantized8(wq: MLXArray, scales: MLXArray, biases: MLXArray?)
    }

    /// Fuses multiple `.hybridQ8` linears sharing the same input dimension `n` into ONE `quantizedMM` call (zero extra RAM).
    static func fuseQ8(_ linears: [MajoranaAttnLinear]) -> MajoranaAttnLinear? {
        var wqs: [MLXArray] = []
        var scs: [MLXArray] = []
        var bss: [MLXArray] = []
        var totalM = 0
        guard let firstN = linears.first?.n else { return nil }
        for lin in linears {
            guard lin.n == firstN, case .quantized8(let wq, let sc, let bs) = lin.storage else { return nil }
            wqs.append(wq)
            scs.append(sc)
            if let bs { bss.append(bs) }
            totalM += lin.m
        }
        let wqCat = concatenated(wqs, axis: 0)
        let scCat = concatenated(scs, axis: 0)
        let bsCat = bss.count == linears.count ? concatenated(bss, axis: 0) : nil
        eval(wqCat, scCat)
        if let bsCat { eval(bsCat) }
        return MajoranaAttnLinear(m: totalM, n: firstN, storage: .quantized8(wq: wqCat, scales: scCat, biases: bsCat))
    }

    private init(m: Int, n: Int, storage: Storage) {
        self.m = m
        self.n = n
        self.storage = storage
    }

    public struct EntrySpec: Decodable, Sendable {
        public let key: String
        public let pfx: String
        public let m: Int
        public let n: Int
        public let rot_in: Int
        public let rot_out: Int
        public let has_rc: Bool?
    }

    private let m: Int
    private let n: Int
    private let storage: Storage

    public init(file: SafetensorsFile, spec: EntrySpec, codebooks: MajoranaCodebooks, mode: MajoranaAttentionMode) throws {
        self.m = spec.m
        self.n = spec.n
        let rb = m / 16
        let cb = n / 16
        let pfx = spec.pfx

        let suRaw = MajoranaBitCodec.unpackSigns(try file.readBytes("\(pfx).su_bits"), rows: 1, dim: n)
        let svRaw = MajoranaBitCodec.unpackSigns(try file.readBytes("\(pfx).sv_bits"), rows: 1, dim: m)
        let ws = try file.readFloats("\(pfx).wscale")[0]
        var inSc = suRaw.map { Float(Float16($0)) }
        var outSc = svRaw.map { Float(Float16($0 * ws)) }

        if spec.has_rc == true {
            let rLo = try file.readFloats("\(pfx).r_lo")[0]
            let rHi = try file.readFloats("\(pfx).r_hi")[0]
            let rQ = MajoranaBitCodec.dequantU8(try file.readBytes("\(pfx).r_u8"), lo: rLo, hi: rHi)
            let cLo = try file.readFloats("\(pfx).c_lo")[0]
            let cHi = try file.readFloats("\(pfx).c_hi")[0]
            let cQ = MajoranaBitCodec.dequantU8(try file.readBytes("\(pfx).c_u8"), lo: cLo, hi: cHi)
            for j in 0 ..< n { inSc[j] *= cQ[j >> 4] }
            for i in 0 ..< m { outSc[i] *= rQ[i] }
        }

        let trellisU16 = try file.readUInt16s("\(pfx).trellis")
        let trellis = MLXArray(trellisU16, [trellisU16.count])
        let wg = try file.readMLXArray("\(pfx).wave_gamma")
        let gmap = MajoranaKernels.waveMapU16(rb: rb, cb: cb)

        switch mode {
        case .purePacked:
            let inArr = MLXArray(inSc.map(Float16.init), [n])
            let outArr = MLXArray(outSc.map(Float16.init), [m])
            let desc = MLXArray([UInt32(0), UInt32(0), UInt32(64), UInt32(1 | (4 << 4) | (3 << 12))])
            eval(trellis, wg, inArr, outArr, desc)
            self.storage = .packed(
                trellis: trellis, wg: wg, gmap: gmap, desc: desc,
                inSc: inArr, outSc: outArr, rotIn: spec.rot_in, rotOut: spec.rot_out, waveStride: wg.dim(1)
            )
        case .hybridQ8:
            // GPU-decode v1_400 matrix in ~1 ms, apply rot_in/rot_out + inSc/outSc, quantize to lossless MLX q8!
            let hatR = MajoranaKernels.dequantV1400HatR(
                trellis: trellis, waveGamma: wg, gmap: gmap, v1STFull: codebooks.v1STFull, rb: rb, cb: cb
            )
            let inArr = MLXArray(inSc, [1, n])
            let outArr = MLXArray(outSc, [m, 1])
            let h1 = MajoranaKernels.rotBlock(hatR, block: spec.rot_in) * inArr
            let h2 = MajoranaKernels.rotBlock(h1.T, block: spec.rot_out).T * outArr
            let wF16 = h2.asType(.float16)
            let (wq, scales, biases) = quantized(wF16, groupSize: 64, bits: 8)
            eval(wq, scales)
            if let biases { eval(biases) }
            self.storage = .quantized8(wq: wq, scales: scales, biases: biases)
        }
    }

    public func callAsFunction(_ x: MLXArray, codebooks: MajoranaCodebooks) -> MLXArray {
        switch storage {
        case .quantized8(let wq, let scales, let biases):
            return quantizedMM(x.asType(.float16), wq, scales: scales, biases: biases, transpose: true, groupSize: 64, bits: 8)
                .asType(.float32)
        case .packed(let trellis, let wg, let gmap, let desc, let inSc, let outSc, let rotIn, let rotOut, let waveStride):
            let orig = x.shape
            let tFlat = orig.dropLast().reduce(1, *)
            let xf = x.reshaped(tFlat, n).asType(.float32) * inSc.asType(.float32)
            let xRot = MajoranaKernels.rotBlock(xf, block: rotIn)
            let eids = MLXArray.zeros([tFlat], dtype: .uint32)
            let z = MajoranaKernels.trellisMatvec(
                xRot: xRot, trellisSlab: trellis, waveGamma: wg, gmap: gmap,
                v4Luts: codebooks.v4Luts, v1TFull: codebooks.v1STFull, desc: desc, expertIds: eids,
                rb: m / 16, cb: n / 16, nSlots: tFlat, waveStride: waveStride, xDiv: 1
            )
            let y = MajoranaKernels.rotBlock(z, block: rotOut) * outSc.asType(.float32)
            var outShape = Array(orig.dropLast())
            outShape.append(m)
            return y.reshaped(outShape)
        }
    }
}

// MARK: - Packed MoE Experts (Fused 256-Entry Gate+Up + 128-Entry Down!)

public final class MajoranaExpertBank {
    public struct GroupSpec: Decodable, Sendable { public let proj: String; public let code: String }
    public struct FP4Spec: Decodable, Sendable { public let proj: String; public let e: Int }

    private struct ColdSlotMeta {
        let byteOffset: Int
        let u16Count: Int
        let wpt: UInt32
        let pcfg: UInt32
    }

    public let m: Int
    public let n: Int
    public let rotIn: Int
    public let rotOut: Int
    public let trellisBytes: Int
    public let isColdFlashSplit: Bool
    public let v4ExpertCount: Int
    public let v1ExpertCount: Int

    private let trellisSlab: MLXArray?
    private let desc: MLXArray?        // [numExperts * 4] uint32 (resident mode)
    private let coldFile: SafetensorsFile?
    private let coldSlots: [ColdSlotMeta]
    private let waveGamma: MLXArray
    private let waveStride: Int
    private let su: MLXArray           // [numExperts, n] float16
    private let svWs: MLXArray         // [numExperts, m] float16
    private let gmap: MLXArray
    private let fp4Weights: [Int: MLXArray]

    /// Packs one or more projections with identical `(m, n, rotIn, rotOut)` (e.g., `["gate", "up"]` -> 256 entries, or `["down"]` -> 128 entries).
    /// When `coldFlashSplit == true`, the packed trellis bytes stay strictly in zero-copy mmap NVMe (`0 bytes` GPU RAM) and only the active
    /// `k=8` routed experts are materialized per token.
    public init(
        file: SafetensorsFile, projections: [String], rotIn: Int, rotOut: Int, m: Int, n: Int,
        groups: [GroupSpec], fp4List: [FP4Spec], coldFlashSplit: Bool = false
    ) throws {
        self.m = m; self.n = n; self.rotIn = rotIn; self.rotOut = rotOut; self.isColdFlashSplit = coldFlashSplit
        let totalSlots = projections.count * 128
        var suAll = [Float16](repeating: 0, count: totalSlots * n)
        var svWsAll = [Float16](repeating: 0, count: totalSlots * m)
        var descArr = [UInt32](repeating: 0, count: totalSlots * 4)
        var coldMeta = Array(repeating: ColdSlotMeta(byteOffset: 0, u16Count: 0, wpt: 0, pcfg: 2), count: totalSlots)
        var waveStrideLocal = 0
        var waveAll: [Float16] = []
        var slabChunks: [[UInt16]] = []
        var totalSlabU16: UInt64 = 0
        var v4Count = 0
        var v1Count = 0

        for (projIdx, proj) in projections.enumerated() {
            let slotBase = projIdx * 128
            for g in groups where g.proj == proj {
                let code = g.code
                let pfx = "\(proj).\(code)"
                let eids = try file.readBytes("\(pfx).e_ids")
                let trInfo = try file.info(for: "\(pfx).trellis")
                let wpt = trInfo.shape[2]
                let wgInfo = try file.info(for: "\(pfx).wave_gamma")
                let wgF16 = try file.readFloat16s("\(pfx).wave_gamma")
                let wsF32 = try file.readFloats("\(pfx).wscale")
                let suF32 = MajoranaBitCodec.unpackSigns(try file.readBytes("\(pfx).su_bits"), rows: eids.count, dim: n)
                let svF32 = MajoranaBitCodec.unpackSigns(try file.readBytes("\(pfx).sv_bits"), rows: eids.count, dim: m)

                if waveStrideLocal == 0 {
                    waveStrideLocal = wgInfo.shape[1]
                    waveAll = [Float16](repeating: 0, count: totalSlots * waveStrideLocal)
                }

                let isV4 = MajoranaCodebooks.v4TBits[code] != nil
                let kind: UInt32 = isV4 ? 0 : 1
                let tbits: UInt32 = isV4 ? MajoranaCodebooks.v4TBits[code]! : MajoranaCodebooks.v1TBits[code]!
                let lutIdx: UInt32 = isV4 ? UInt32(MajoranaCodebooks.v4Order.firstIndex(of: code)!) : (tbits - 1)
                let pcfg: UInt32 = kind | (tbits << 4) | (lutIdx << 12)
                if isV4 { v4Count += eids.count } else { v1Count += eids.count }

                let perExpU16 = UInt64(trInfo.shape[1] * wpt)
                for (i, rawE) in eids.enumerated() {
                    let e = slotBase + Int(rawE)
                    let ws = wsF32[i]
                    for j in 0 ..< n { suAll[e * n + j] = Float16(suF32[i * n + j]) }
                    for j in 0 ..< m { svWsAll[e * m + j] = Float16(svF32[i * m + j] * ws) }
                    for j in 0 ..< waveStrideLocal { waveAll[e * waveStrideLocal + j] = wgF16[i * waveStrideLocal + j] }
                    if coldFlashSplit {
                        coldMeta[e] = ColdSlotMeta(
                            byteOffset: trInfo.byteStart + i * Int(perExpU16) * 2,
                            u16Count: Int(perExpU16),
                            wpt: UInt32(wpt),
                            pcfg: pcfg
                        )
                    } else {
                        let off = totalSlabU16 + UInt64(i) * perExpU16
                        descArr[e * 4 + 0] = UInt32(off & 0xFFFF_FFFF)
                        descArr[e * 4 + 1] = UInt32((off >> 32) & 0xFFFF_FFFF)
                        descArr[e * 4 + 2] = UInt32(wpt)
                        descArr[e * 4 + 3] = pcfg
                    }
                }
                if coldFlashSplit {
                    totalSlabU16 += UInt64(trInfo.byteCount / 2)
                } else {
                    let trU16 = try file.readUInt16s("\(pfx).trellis")
                    totalSlabU16 += UInt64(trU16.count)
                    slabChunks.append(trU16)
                }
            }
        }

        // Decode rare FP4 outlier overrides (only 8 total across all 24 layers!)
        var fp4Dict: [Int: MLXArray] = [:]
        for (projIdx, proj) in projections.enumerated() {
            let slotBase = projIdx * 128
            for fp4 in fp4List where fp4.proj == proj {
                let pfx = "fp4.\(proj).\(fp4.e)"
                let codesU8 = try file.readBytes("\(pfx).codes")
                let scalesU8 = try file.readBytes("\(pfx).scales")
                let amax = try file.readFloats("\(pfx).amax")
                let mult = file.hasTensor("\(pfx).mult") ? try file.readFloats("\(pfx).mult") : nil
                let wF16 = MajoranaBitCodec.dequantFP4ToFloat16(
                    codesU8: codesU8, scalesU8: scalesU8, amax: amax, mult: mult, rows: m, cols: n
                )
                let arrT = contiguous(MLXArray(wF16, [m, n]).T)
                eval(arrT)
                let slot = slotBase + fp4.e
                fp4Dict[slot] = arrT
                descArr[slot * 4 + 3] = 2 // kind=2 FP4 override
                coldMeta[slot] = ColdSlotMeta(byteOffset: 0, u16Count: 0, wpt: 0, pcfg: 2)
            }
        }

        self.trellisBytes = Int(totalSlabU16) * 2
        self.v4ExpertCount = v4Count
        self.v1ExpertCount = v1Count
        self.waveGamma = MLXArray(waveAll, [totalSlots, waveStrideLocal])
        self.waveStride = waveStrideLocal
        self.su = MLXArray(suAll, [totalSlots, n])
        self.svWs = MLXArray(svWsAll, [totalSlots, m])
        self.gmap = MajoranaKernels.waveMapU16(rb: m / 16, cb: n / 16)
        self.fp4Weights = fp4Dict

        if coldFlashSplit {
            self.trellisSlab = nil
            self.desc = nil
            self.coldFile = file
            self.coldSlots = coldMeta
            eval(waveGamma, su, svWs)
        } else {
            var flatSlab = [UInt16]()
            flatSlab.reserveCapacity(Int(totalSlabU16))
            for chunk in slabChunks { flatSlab.append(contentsOf: chunk) }
            slabChunks.removeAll()
            let slabArr = MLXArray(flatSlab, [flatSlab.count])
            let descMLX = MLXArray(descArr, [descArr.count])
            self.trellisSlab = slabArr
            self.desc = descMLX
            self.coldFile = nil
            self.coldSlots = []
            eval(slabArr, waveGamma, su, svWs, descMLX)
        }
    }

    /// Executes batched expert matvec on `x` (`[1, n]`, `[N, n]`, or `[nSlots, n]`) for `expertIds` (`[nSlots]` UInt32).
    /// Resident mode has zero CPU–GPU syncs; cold flash-split mode streams only the active routed experts from zero-copy mmap NVMe.
    public func matvec(x: MLXArray, expertIds: MLXArray, codebooks: MajoranaCodebooks) -> MLXArray {
        let nSlots = expertIds.dim(0)
        let xIn: MLXArray
        if x.dim(0) == nSlots || x.dim(0) == 1 {
            xIn = x
        } else {
            xIn = repeated(x, count: nSlots / x.dim(0), axis: 0)
        }

        let xRot: MLXArray
        if rotIn == 384 || rotIn == 768 {
            xRot = MajoranaKernels.fwht12Scale(x: xIn, scaleBank: su, expertIds: expertIds, block: rotIn, preScale: true)
        } else {
            xRot = MajoranaKernels.rotBlock(xIn.asType(.float32) * su.take(expertIds, axis: 0).asType(.float32), block: rotIn)
        }

        let z: MLXArray
        if isColdFlashSplit, let coldFile {
            let idsHost = expertIds.asArray(UInt32.self)
            var totalU16 = 0
            for rawID in idsHost { totalU16 += coldSlots[Int(rawID)].u16Count }
            var ephemSlab = [UInt16](unsafeUninitializedCapacity: max(totalU16, 1)) { buf, initCount in
                coldFile.data.withUnsafeBytes { raw in
                    guard let base = raw.baseAddress else { initCount = 0; return }
                    var cursor = 0
                    for rawID in idsHost {
                        let meta = coldSlots[Int(rawID)]
                        if meta.u16Count > 0 {
                            memcpy(buf.baseAddress!.advanced(by: cursor), base.advanced(by: meta.byteOffset), meta.u16Count * 2)
                            cursor += meta.u16Count
                        }
                    }
                    if cursor == 0 { buf[0] = 0; cursor = 1 }
                    initCount = cursor
                }
            }
            var localDesc = [UInt32](repeating: 0, count: nSlots * 4)
            var offsetU16: UInt64 = 0
            for (s, rawID) in idsHost.enumerated() {
                let meta = coldSlots[Int(rawID)]
                localDesc[s * 4 + 0] = UInt32(offsetU16 & 0xFFFF_FFFF)
                localDesc[s * 4 + 1] = UInt32((offsetU16 >> 32) & 0xFFFF_FFFF)
                localDesc[s * 4 + 2] = meta.wpt
                localDesc[s * 4 + 3] = meta.pcfg
                offsetU16 += UInt64(meta.u16Count)
            }
            let localIds = MLXArray(Array(0 ..< UInt32(nSlots)))
            let localWG = waveGamma.take(expertIds, axis: 0)
            let ephemArr = MLXArray(ephemSlab, [ephemSlab.count])
            ephemSlab.removeAll()
            z = MajoranaKernels.trellisMatvec(
                xRot: xRot, trellisSlab: ephemArr, waveGamma: localWG, gmap: gmap,
                v4Luts: codebooks.v4Luts, v1TFull: codebooks.v1ETFull, desc: MLXArray(localDesc, [localDesc.count]),
                expertIds: localIds, rb: m / 16, cb: n / 16, nSlots: nSlots, waveStride: waveStride, xDiv: 1
            )
        } else {
            z = MajoranaKernels.trellisMatvec(
                xRot: xRot, trellisSlab: trellisSlab!, waveGamma: waveGamma, gmap: gmap,
                v4Luts: codebooks.v4Luts, v1TFull: codebooks.v1ETFull, desc: desc!, expertIds: expertIds,
                rb: m / 16, cb: n / 16, nSlots: nSlots, waveStride: waveStride, xDiv: 1
            )
        }

        var y: MLXArray
        if rotOut == 384 || rotOut == 768 {
            y = MajoranaKernels.fwht12Scale(x: z, scaleBank: svWs, expertIds: expertIds, block: rotOut, preScale: false)
        } else {
            y = MajoranaKernels.rotBlock(z, block: rotOut) * svWs.take(expertIds, axis: 0).asType(.float32)
        }

        if !fp4Weights.isEmpty {
            let xF16 = xIn.asType(.float16)
            for (fp4Slot, wFP4T) in fp4Weights {
                let mask = (expertIds .== UInt32(fp4Slot)).expandedDimensions(axis: 1)
                let yFP4 = matmul(xF16, wFP4T).asType(.float32)
                y = which(mask, yFP4, y)
            }
        }
        return y
    }
}

// MARK: - Ops & 48-Visit KV/Conv Cache

private enum MajoranaOps {
    private nonisolated(unsafe) static let compiledL2Clip: ([MLXArray]) -> [MLXArray] = compile(shapeless: true) { args in
        let xf = args[0].asType(.float32)
        let norm = sqrt(sum(xf * xf, axis: -1, keepDims: true))
        return [xf * minimum(args[1] / (norm + 1e-6), MLXArray(Float(1.0)))]
    }

    private nonisolated(unsafe) static let compiledSoftcapSwiGLU: ([MLXArray]) -> [MLXArray] = compile(shapeless: true) { args in
        let yg = args[0], yu = args[1], gCap = args[2], uCap = args[3]
        let g = (tanh(yg / gCap) * gCap) * sigmoid(yg)
        let u = tanh(yu / uCap) * uCap
        return [g * u]
    }

    private nonisolated(unsafe) static let compiledShortConv1: ([MLXArray]) -> [MLXArray] = compile(shapeless: true) { args in
        let ctx = args[0], w = args[1], xf = args[2], invS = args[3]
        let weighted = sum(ctx * w.expandedDimensions(axis: 0), axis: 1, keepDims: true)
        return [(weighted + xf) * invS]
    }

    private nonisolated(unsafe) static let compiledGateBlend: ([MLXArray]) -> [MLXArray] = compile(shapeless: true) { args in
        let hf = args[0], mf = args[1]
        let fg = tanh(args[2].asType(.float32))
        let mg = tanh(args[3].asType(.float32))
        return [(1.0 - fg) * hf + mg * mf]
    }

    private nonisolated(unsafe) static var onesCache: [Int: MLXArray] = [:]
    private static func onesWeight(_ dim: Int) -> MLXArray {
        if let hit = onesCache[dim] { return hit }
        let arr = MLXArray.ones([dim], dtype: .float32)
        eval(arr)
        onesCache[dim] = arr
        return arr
    }

    static func rmsNorm(_ x: MLXArray, weight: MLXArray? = nil, eps: Float = 1e-6) -> MLXArray {
        let xf = x.asType(.float32)
        return MLXFast.rmsNorm(xf, weight: weight ?? onesWeight(xf.dim(-1)), eps: eps)
    }

    static func l2Clip(_ x: MLXArray, threshold: MLXArray) -> MLXArray {
        compiledL2Clip([x, threshold])[0]
    }

    static func softcapSwiGLU(_ yg: MLXArray, _ yu: MLXArray, gateCap: MLXArray, upCap: MLXArray) -> MLXArray {
        compiledSoftcapSwiGLU([yg, yu, gateCap, upCap])[0]
    }

    static func shortConv1(_ ctx: MLXArray, w: MLXArray, xf: MLXArray, invS: MLXArray) -> MLXArray {
        compiledShortConv1([ctx, w, xf, invS])[0]
    }

    static func logScale(_ x: MLXArray, posIds: MLXArray, alpha: Float, nFloor: Int) -> MLXArray {
        let ratio = (posIds.asType(.float32) + 1.0) / Float(nFloor)
        let tau = 1.0 + alpha * log(maximum(ratio, MLXArray(Float(1.0))))
        return x.asType(.float32) * tau.reshaped(tau.shape + [1, 1])
    }

    static func blockAttnRes(query: MLXArray, blockStates: [MLXArray], partial: MLXArray) -> [MLXArray] {
        let stackedArr = concatenated((blockStates + [partial.asType(.float32)]).map { $0.expandedDimensions(axis: -2) }, axis: -2)
        let H = stackedArr.dim(-1)
        let q = query.asType(.float32).reshaped(-1, H)
        let stN = rmsNorm(stackedArr, eps: 1e-6)
        let scores = matmul(q, stN.transposed(0, 1, 3, 2)) * Float(1.0 / Double(H).squareRoot())
        let w = softmax(scores, axis: -1)
        let out = matmul(w, stN)
        return (0 ..< q.dim(0)).map { i in out[0..., 0..., i, 0...] }
    }

    static func messageGate(_ h: MLXArray, msg: MLXArray, downWT: MLXArray, forgetWT: MLXArray, gainWT: MLXArray) -> MLXArray {
        let hf = h.asType(.float32)
        let mf = msg.asType(.float32)
        let cat = concatenated([rmsNorm(hf, eps: 1e-6), rmsNorm(mf, eps: 1e-6)], axis: -1).asType(downWT.dtype)
        let g = matmul(cat, downWT)
        return compiledGateBlend([hf, mf, matmul(g, forgetWT), matmul(g, gainWT)])[0]
    }
}

public final class MajoranaCache {
    var keys: [MLXArray?]
    var values: [MLXArray?]
    var conv: [[MLXArray?]]
    public var seqLen = 0
    let slidingWindow: Int

    public init(totalVisits: Int, slidingWindow: Int) {
        self.keys = Array(repeating: nil, count: totalVisits)
        self.values = Array(repeating: nil, count: totalVisits)
        self.conv = Array(repeating: Array(repeating: nil, count: 4), count: totalVisits)
        self.slidingWindow = slidingWindow
    }

    func updateKV(slot: Int, k: MLXArray, v: MLXArray, isSliding: Bool) -> (MLXArray, MLXArray) {
        let kf = k.asType(.float16), vf = v.asType(.float16)
        var K = keys[slot].map { concatenated([$0, kf], axis: 2) } ?? kf
        var V = values[slot].map { concatenated([$0, vf], axis: 2) } ?? vf
        if isSliding && K.dim(2) > slidingWindow {
            let start = K.dim(2) - slidingWindow
            K = contiguous(K[0..., 0..., start..., 0...])
            V = contiguous(V[0..., 0..., start..., 0...])
        }
        keys[slot] = K
        values[slot] = V
        return (K, V)
    }

    func updateConv(slot: Int, idx: Int, x: MLXArray, kernelSize: Int) -> MLXArray {
        let B = x.dim(0), T = x.dim(1), C = x.dim(2)
        let need = kernelSize - 1
        let prev = conv[slot][idx] ?? MLXArray.zeros([B, need, C], dtype: .float32)
        let full = concatenated([prev, x], axis: 1)
        if T >= need {
            conv[slot][idx] = x[0..., (T - need)..., 0...]
        } else {
            conv[slot][idx] = concatenated([prev[0..., T..., 0...], x], axis: 1)
        }
        return full
    }
}

// MARK: - Decoder Layer & Full 24-Layer / 48-Visit MajoranaModel

public final class MajoranaLayer {
    public let layerIndex: Int
    public let isSliding: Bool
    public let isLoop: Bool
    public let isBoundary: Bool
    public let gateUpExperts: MajoranaExpertBank
    public let downExperts: MajoranaExpertBank

    private let cfg: MajoranaTextConfig
    private let qRelGateFused: MajoranaAttnLinear?
    private let qLin, relLin, oGate: MajoranaAttnLinear?
    private let kLin, vLin, oLin: MajoranaAttnLinear
    private let attnInQ: MLXArray?
    private let mlpInQ, postAttnLn, qScale, relScale, relProj, sinkWT, postAttnConvW, postMlpConvW, routerWT, routerBias: MLXArray
    private let inLn, qInLn, kInLn, vInLn: MLXArray?
    private let kConvW, vConvW, kDynSt, kDynPrT, vDynSt, vDynPrT: MLXArray?
    private let qCtrl, kCtrl, vCtrl, mlpCtrl: (MLXArray, MLXArray, MLXArray)?
    private let gateUpOffset128, qkThrArr, relThrArr, gateCapArr, upCapArr, invSqrt5Arr: MLXArray

    init(
        layerIndex: Int, cfg: MajoranaTextConfig, weightsDir: URL,
        attnMap: inout [String: MajoranaAttnLinear], spineMXFP8: [String: MLXArray],
        spineTrellis: [String: MLXArray], extras: [String: MLXArray],
        coldFlashSplit: Bool = false
    ) throws {
        self.layerIndex = layerIndex
        self.cfg = cfg
        self.isSliding = cfg.localLayerIds.contains(layerIndex)
        self.isLoop = layerIndex >= cfg.loopConfig.coreStart && layerIndex < cfg.loopConfig.coreEnd
        self.isBoundary = (layerIndex % cfg.nLayersPerAttnResBlock) == 0

        let p = "model.llm.layers.\(layerIndex)."
        let rawQ = attnMap.removeValue(forKey: p + "attn.wq_du.weight")!
        kLin = attnMap.removeValue(forKey: p + "attn.wk_dv.weight")!
        vLin = attnMap.removeValue(forKey: p + "attn.wv_dv.weight")!
        oLin = attnMap.removeValue(forKey: p + "attn.wo_ud.weight")!
        let rawGate = attnMap.removeValue(forKey: p + "attn.gate_attn.weight")!
        let rawRel = attnMap.removeValue(forKey: p + "attn.wr_du.weight")!
        if let fused = MajoranaAttnLinear.fuseQ8([rawQ, rawRel, rawGate]) {
            qRelGateFused = fused
            qLin = nil; relLin = nil; oGate = nil
        } else {
            qRelGateFused = nil
            qLin = rawQ; relLin = rawRel; oGate = rawGate
        }

        attnInQ = layerIndex > 0 ? extras["model.llm.attn_res.attn_queries.\(layerIndex - 1)"] : nil
        mlpInQ = extras["model.llm.attn_res.mlp_queries.\(layerIndex)"]!
        if isSliding {
            inLn = extras[p + "attn_norm.weight"]!
            qInLn = nil; kInLn = nil; vInLn = nil
            kConvW = contiguous(extras[p + "attn.k_sconv.weight"]![0..., 0, 0...].T)
            vConvW = contiguous(extras[p + "attn.v_sconv.weight"]![0..., 0, 0...].T)
            kDynSt = nil; kDynPrT = nil; vDynSt = nil; vDynPrT = nil
        } else {
            inLn = nil
            qInLn = extras[p + "q_input_norm.weight"]!
            kInLn = extras[p + "k_input_norm.weight"]!
            vInLn = extras[p + "v_input_norm.weight"]!
            kConvW = nil; vConvW = nil
            let nH = cfg.numKeyValueHeads, hD = cfg.headDim, K = cfg.sconvKernelSize
            kDynSt = contiguous(extras[p + "attn.k_sconv.static_w"]!.T.reshaped(1, 1, nH, hD, K))
            vDynSt = contiguous(extras[p + "attn.v_sconv.static_w"]!.T.reshaped(1, 1, nH, hD, K))
            kDynPrT = contiguous(spineTrellis[p + "attn.k_sconv.weight_proj"]!.T)
            vDynPrT = contiguous(spineTrellis[p + "attn.v_sconv.weight_proj"]!.T)
        }

        postAttnLn = extras[p + "mlp_norm.weight"]!
        qScale = extras[p + "attn.q_l2_clip.scale"]!
        relScale = extras[p + "attn.rel_l2_clip.scale"]!
        relProj = extras[p + "attn.rel_logits_proj.proj"]!
        sinkWT = contiguous(extras[p + "attn.attn_sink_proj.weight"]!.T)
        postAttnConvW = contiguous(extras[p + "attn_sconv.weight"]![0..., 0, 0...].T)
        postMlpConvW = contiguous(extras[p + "mlp_sconv.weight"]![0..., 0, 0...].T)
        routerWT = contiguous(extras[p + "mlp.gate.weight"]!.T)
        routerBias = extras[p + "mlp.gate.bias"]!.reshaped(1, -1)

        if isLoop {
            func ctrl(_ name: String) -> (MLXArray, MLXArray, MLXArray) {
                let d = contiguous(spineMXFP8[p + "controllers.\(name).down_weight"]!.T)
                let f = contiguous(spineMXFP8[p + "controllers.\(name).forget_weight"]!.T)
                let g = contiguous(spineMXFP8[p + "controllers.\(name).gain_weight"]!.T)
                eval(d, f, g)
                return (d, f, g)
            }
            qCtrl = ctrl("attn"); kCtrl = ctrl("k"); vCtrl = ctrl("v"); mlpCtrl = ctrl("mlp")
        } else {
            qCtrl = nil; kCtrl = nil; vCtrl = nil; mlpCtrl = nil
        }

        let lp = weightsDir.appending(path: String(format: "packed/experts/L%02d.safetensors", layerIndex))
        let fh = try SafetensorsFile(url: lp)
        let groups = try fh.decodeMetadataJSON([MajoranaExpertBank.GroupSpec].self, key: "groups")
        let rotBlocks = try fh.decodeMetadataJSON([String: [Int]].self, key: "rot_blocks")
        let fp4List: [MajoranaExpertBank.FP4Spec] = fh.metadata["fp4"].flatMap {
            try? JSONDecoder().decode([MajoranaExpertBank.FP4Spec].self, from: Data($0.utf8))
        } ?? []

        let gRot = rotBlocks["gate"]!
        let dRot = rotBlocks["down"]!
        // Fuse gate (0..127) + up (128..255) into ONE 256-entry bank for 1-launch 16-slot Metal MoE!
        gateUpExperts = try MajoranaExpertBank(
            file: fh, projections: ["gate", "up"], rotIn: gRot[0], rotOut: gRot[1],
            m: cfg.intermediateSize, n: cfg.hiddenSize, groups: groups, fp4List: fp4List,
            coldFlashSplit: coldFlashSplit
        )
        downExperts = try MajoranaExpertBank(
            file: fh, projections: ["down"], rotIn: dRot[0], rotOut: dRot[1],
            m: cfg.hiddenSize, n: cfg.intermediateSize, groups: groups, fp4List: fp4List,
            coldFlashSplit: coldFlashSplit
        )
        gateUpOffset128 = MLXArray(UInt32(128))
        qkThrArr = MLXArray(cfg.qkL2ClipThreshold)
        relThrArr = MLXArray(cfg.relL2ClipThreshold)
        gateCapArr = MLXArray(cfg.mlpGateSoftcap)
        upCapArr = MLXArray(cfg.mlpUpSoftcap)
        invSqrt5Arr = MLXArray(Float(1.0 / 5.0.squareRoot()))
        eval(sinkWT, routerWT, postAttnConvW, postMlpConvW, gateUpOffset128, qkThrArr, relThrArr, gateCapArr, upCapArr, invSqrt5Arr)
    }

    private func shortConv(_ x: MLXArray, w: MLXArray, cache: MajoranaCache, slot: Int, idx: Int) -> MLXArray {
        let K = w.dim(0)
        let xf = x.asType(.float32)
        let ctx = cache.updateConv(slot: slot, idx: idx, x: xf, kernelSize: K)
        let T = xf.dim(1)
        if K == 4 && T == 1 {
            return MajoranaOps.shortConv1(ctx, w: w, xf: xf, invS: invSqrt5Arr)
        }
        let invS = Float(1.0 / Double(K + 1).squareRoot())
        let c0 = ctx[0..., 0 ..< T, 0...] * w[0 ..< 1, 0...].expandedDimensions(axis: 0)
        let c1 = ctx[0..., 1 ..< (T + 1), 0...] * w[1 ..< 2, 0...].expandedDimensions(axis: 0)
        let c2 = ctx[0..., 2 ..< (T + 2), 0...] * w[2 ..< 3, 0...].expandedDimensions(axis: 0)
        let c3 = ctx[0..., 3 ..< (T + 3), 0...] * w[3 ..< 4, 0...].expandedDimensions(axis: 0)
        return (c0 + c1 + c2 + c3 + xf) * invS
    }

    private func dynShortConv(
        _ x: MLXArray, dynIn: MLXArray, st: MLXArray, prT: MLXArray, nH: Int,
        cache: MajoranaCache, slot: Int, idx: Int
    ) -> MLXArray {
        let B = x.dim(0), T = x.dim(1), C = x.dim(2)
        let K = st.dim(4), hD = C / nH
        let xf = x.asType(.float32)
        let ctx = cache.updateConv(slot: slot, idx: idx, x: xf, kernelSize: K)
        let invS = Float(1.0 / Double(2 * K + 1).squareRoot())
        let dyn = matmul(dynIn.asType(.float32), prT).reshaped(B, T, nH, 1, K)
        let w = st + dyn
        let c0 = ctx[0..., 3 ..< (T + 3), 0...].reshaped(B, T, nH, hD) * w[0..., 0..., 0..., 0..., 0]
        let c1 = ctx[0..., 2 ..< (T + 2), 0...].reshaped(B, T, nH, hD) * w[0..., 0..., 0..., 0..., 1]
        let c2 = ctx[0..., 1 ..< (T + 1), 0...].reshaped(B, T, nH, hD) * w[0..., 0..., 0..., 0..., 2]
        let c3 = ctx[0..., 0 ..< T, 0...].reshaped(B, T, nH, hD) * w[0..., 0..., 0..., 0..., 3]
        return ((c0 + c1 + c2 + c3).reshaped(B, T, C) + xf) * invS
    }

    public final class StepProfile {
        public var attnSec: Double = 0
        public var moeSec: Double = 0
        public var headSec: Double = 0
        public var embedSec: Double = 0
        public init() {}
    }

    func callAsFunction(
        _ h: MLXArray, blockStates: [MLXArray], posIds: MLXArray,
        cache: MajoranaCache, slot: Int, codebooks: MajoranaCodebooks, msgs: [MLXArray]? = nil,
        profile: StepProfile? = nil
    ) -> MLXArray {
        let B = h.dim(0), T = h.dim(1), H = h.dim(2)
        let resIn = h
        let tA0 = profile != nil ? CFAbsoluteTimeGetCurrent() : 0

        let qIn, kIn, vIn: MLXArray
        if isSliding {
            let x0 = attnInQ.map { MajoranaOps.blockAttnRes(query: $0, blockStates: blockStates, partial: h)[0] } ?? h
            if let msgs, let qc = qCtrl, let kc = kCtrl, let vc = vCtrl {
                qIn = MajoranaOps.rmsNorm(MajoranaOps.messageGate(x0, msg: msgs[0], downWT: qc.0, forgetWT: qc.1, gainWT: qc.2), weight: inLn!)
                kIn = MajoranaOps.rmsNorm(MajoranaOps.messageGate(x0, msg: msgs[1], downWT: kc.0, forgetWT: kc.1, gainWT: kc.2), weight: inLn!)
                vIn = MajoranaOps.rmsNorm(MajoranaOps.messageGate(x0, msg: msgs[2], downWT: vc.0, forgetWT: vc.1, gainWT: vc.2), weight: inLn!)
            } else {
                let normed = MajoranaOps.rmsNorm(x0, weight: inLn!)
                qIn = normed; kIn = normed; vIn = normed
            }
        } else {
            let trio = MajoranaOps.blockAttnRes(query: attnInQ!, blockStates: blockStates, partial: h)
            var qH = trio[0], kH = trio[1], vH = trio[2]
            if let msgs, let qc = qCtrl, let kc = kCtrl, let vc = vCtrl {
                qH = MajoranaOps.messageGate(qH, msg: msgs[0], downWT: qc.0, forgetWT: qc.1, gainWT: qc.2)
                kH = MajoranaOps.messageGate(kH, msg: msgs[1], downWT: kc.0, forgetWT: kc.1, gainWT: kc.2)
                vH = MajoranaOps.messageGate(vH, msg: msgs[2], downWT: vc.0, forgetWT: vc.1, gainWT: vc.2)
            }
            qIn = MajoranaOps.rmsNorm(qH, weight: qInLn!)
            kIn = MajoranaOps.rmsNorm(kH, weight: kInLn!)
            vIn = MajoranaOps.rmsNorm(vH, weight: vInLn!)
        }

        let nQ = cfg.numAttentionHeads, nKV = cfg.numKeyValueHeads, D = cfg.headDim
        let qDim = nQ * D
        let relDim = nQ * cfg.dRel
        let qRaw, relRaw, gateRaw: MLXArray
        if let qRelGateFused {
            let qrg = qRelGateFused(qIn, codebooks: codebooks)
            qRaw = qrg[0..., 0..., 0 ..< qDim]
            relRaw = qrg[0..., 0..., qDim ..< (qDim + relDim)]
            gateRaw = qrg[0..., 0..., (qDim + relDim)...]
        } else {
            qRaw = qLin!(qIn, codebooks: codebooks)
            relRaw = relLin!(qIn, codebooks: codebooks)
            gateRaw = oGate!(qIn, codebooks: codebooks)
        }

        var q = qRaw.reshaped(B, T, nQ, D)
        q = MajoranaOps.l2Clip(q * qScale, threshold: qkThrArr)
        if !isSliding { q = MajoranaOps.logScale(q, posIds: posIds, alpha: cfg.logScalingAlpha, nFloor: cfg.logScalingNFloor) }
        q = q.transposed(0, 2, 1, 3)

        var kRaw = kLin(kIn, codebooks: codebooks)
        var vRaw = vLin(vIn, codebooks: codebooks)
        if isSliding {
            kRaw = shortConv(kRaw, w: kConvW!, cache: cache, slot: slot, idx: 0)
            vRaw = shortConv(vRaw, w: vConvW!, cache: cache, slot: slot, idx: 1)
        } else {
            kRaw = dynShortConv(kRaw, dynIn: kIn, st: kDynSt!, prT: kDynPrT!, nH: nKV, cache: cache, slot: slot, idx: 0)
            vRaw = dynShortConv(vRaw, dynIn: vIn, st: vDynSt!, prT: vDynPrT!, nH: nKV, cache: cache, slot: slot, idx: 1)
        }

        let k = MajoranaOps.l2Clip(kRaw.reshaped(B, T, nKV, D), threshold: qkThrArr).transposed(0, 2, 1, 3)
        let v = MajoranaOps.rmsNorm(vRaw.reshaped(B, T, nKV, D)).transposed(0, 2, 1, 3)
        let (kAll, vAll) = cache.updateKV(slot: slot, k: k, v: v, isSliding: isSliding)
        let kvLen = kAll.dim(2)

        var relSt = relRaw.reshaped(B, T, nQ, cfg.dRel)
        relSt = MajoranaOps.l2Clip(relSt * relScale, threshold: relThrArr)
        if !isSliding { relSt = MajoranaOps.logScale(relSt, posIds: posIds, alpha: cfg.logScalingAlpha, nFloor: cfg.logScalingNFloor) }
        let relLogits = matmul(relSt, relProj).transposed(0, 2, 1, 3)

        let nRep = nQ / nKV
        let qg = q.reshaped(B, nKV, nRep, T, D)
        let kg = kAll.asType(.float32).expandedDimensions(axis: 2)
        let vg = vAll.asType(.float32).expandedDimensions(axis: 2)
        let sinks = matmul(qIn, sinkWT).transposed(0, 2, 1).expandedDimensions(axis: -1)
        var scores: MLXArray
        if T == 1 {
            // Exact T==1 fast path: relDist = [kvLen-1, ..., 0], allowed is identically all-true!
            let posBias: MLXArray
            if kvLen <= cfg.relExtent {
                posBias = relLogits[0..., 0..., 0..., 0 ..< kvLen][0..., 0..., 0..., .stride(by: -1)]
            } else {
                let pad = MLXArray.zeros([B, nQ, 1, kvLen - cfg.relExtent], dtype: .float32)
                posBias = concatenated([pad, relLogits[0..., 0..., 0..., .stride(by: -1)]], axis: -1)
            }
            scores = matmul(qg, kg.transposed(0, 1, 2, 4, 3)) * Float(1.0 / Double(D).squareRoot()) + posBias.reshaped(B, nKV, nRep, 1, kvLen)
        } else {
            let qPos = posIds[0]
            let kvEnd = cache.seqLen + T
            let kvPos = MLXArray(Int32(kvEnd - kvLen) ..< Int32(kvEnd))
            let relDist = qPos.expandedDimensions(axis: 1) - kvPos.expandedDimensions(axis: 0)
            let validRel = (relDist .>= 0) .&& (relDist .< Int32(cfg.relExtent))
            let gIdx = broadcast(clip(relDist, min: 0, max: cfg.relExtent - 1).reshaped(1, 1, T, kvLen), to: [B, nQ, T, kvLen])
            let posBias = which(validRel.reshaped(1, 1, T, kvLen), takeAlong(relLogits, gIdx, axis: -1), MLXArray(Float(0.0)))
            let allowed = isSliding ? ((relDist .>= 0) .&& (relDist .< Int32(cfg.slidingWindowSize))) : (relDist .>= 0)
            scores = matmul(qg, kg.transposed(0, 1, 2, 4, 3)) * Float(1.0 / Double(D).squareRoot()) + posBias.reshaped(B, nKV, nRep, T, kvLen)
            scores = which(allowed.reshaped(1, 1, 1, T, kvLen), scores, MLXArray(Float(-1e9)))
        }
        let probs = softmax(concatenated([scores, sinks.reshaped(B, nKV, nRep, T, 1)], axis: -1), axis: -1)[0..., 0..., 0..., 0..., ..<kvLen]
        var attnOut = matmul(probs, vg).reshaped(B, nQ, T, D).transposed(0, 2, 1, 3).reshaped(B, T, nQ * D)
        attnOut = oLin(attnOut * sigmoid(gateRaw), codebooks: codebooks)
        attnOut = shortConv(attnOut, w: postAttnConvW, cache: cache, slot: slot, idx: 2)
        if let profile {
            eval(attnOut)
            profile.attnSec += CFAbsoluteTimeGetCurrent() - tA0
        }

        let tM0 = profile != nil ? CFAbsoluteTimeGetCurrent() : 0
        let localBlocks = isBoundary ? (blockStates + [resIn.asType(.float32)]) : blockStates
        let residual = isBoundary ? attnOut : (resIn.asType(.float32) + attnOut)
        var hMlp = MajoranaOps.blockAttnRes(query: mlpInQ, blockStates: localBlocks, partial: residual)[0]
        if let msgs, let mc = mlpCtrl {
            hMlp = MajoranaOps.messageGate(hMlp, msg: msgs[3], downWT: mc.0, forgetWT: mc.1, gainWT: mc.2)
        }
        hMlp = MajoranaOps.rmsNorm(hMlp, weight: postAttnLn)

        // MoE Routing + Fused Single-Dispatch Gate+Up -> Compiled Softcapped SwiGLU -> Down
        let N = B * T
        let kTop = cfg.numExpertsPerTok
        let flat = hMlp.reshaped(N, H).asType(.float32)
        let scoresR = sigmoid(matmul(flat, routerWT))
        let biased = scoresR + routerBias
        let idxTop = argPartition(-biased, kth: kTop - 1, axis: -1)[0..., ..<kTop]
        let wRaw = takeAlong(scoresR, idxTop, axis: -1)
        let wNorm = (wRaw / (sum(wRaw, axis: -1, keepDims: true) + 1e-20)) * cfg.routeScale
        let eids = idxTop.reshaped(-1).asType(.uint32)

        // Single 16-slot dispatch for BOTH gate (eids) AND up (eids + 128)!
        let nSlots = N * kTop
        let eidsDual = concatenated([eids, eids + gateUpOffset128], axis: 0)
        let flatDual: MLXArray
        if N == 1 {
            flatDual = flat // broadcasts [1, 2304] directly against [16, 2304] su!
        } else {
            let flatRep = repeated(flat, count: kTop, axis: 0)
            flatDual = concatenated([flatRep, flatRep], axis: 0)
        }
        let yDual = gateUpExperts.matvec(x: flatDual, expertIds: eidsDual, codebooks: codebooks)
        let yg = yDual[0 ..< nSlots]
        let yu = yDual[nSlots ..< (2 * nSlots)]

        let act = MajoranaOps.softcapSwiGLU(yg, yu, gateCap: gateCapArr, upCap: upCapArr)
        let yd = downExperts.matvec(x: act, expertIds: eids, codebooks: codebooks)
        var mlpOut = sum(yd.reshaped(N, kTop, H) * wNorm.expandedDimensions(axis: -1), axis: 1).reshaped(B, T, H)
        mlpOut = shortConv(mlpOut, w: postMlpConvW, cache: cache, slot: slot, idx: 3)
        let out = residual + mlpOut
        if let profile {
            eval(out)
            profile.moeSec += CFAbsoluteTimeGetCurrent() - tM0
        }
        return out
    }
}

public final class MajoranaModel {
    public struct LayerMemoryStats: Sendable {
        public let layerIndex: Int
        public let isLoopCore: Bool
        public let trellisBytes: Int
        public let v4Count: Int
        public let v1Count: Int
    }

    public let cfg: MajoranaTextConfig
    public let mode: MajoranaAttentionMode
    public let memoryMode: MajoranaMemoryMode
    public let codebooks: MajoranaCodebooks
    public let embed: MajoranaMmapEmbed
    public let lmHead: MajoranaUnifiedLMHead
    public let layers: [MajoranaLayer]
    public let loadSeconds: Double

    private let finalInQ: MLXArray
    private let finalNormW: MLXArray
    private let crossQ: MLXArray
    private let crossKVQ: MLXArray

    private struct MXFP8Spec: Decodable { let key: String; let pfx: String }

    public init(
        weightsDirectory: URL,
        mode: MajoranaAttentionMode = .hybridQ8,
        memoryMode: MajoranaMemoryMode = .allInRAM
    ) throws {
        let t0 = CFAbsoluteTimeGetCurrent()
        let localCfg = try MajoranaTextConfig.load(from: weightsDirectory.appending(path: "config.json"))
        let localCodebooks = try MajoranaCodebooks(weightsDirectory: weightsDirectory)
        self.cfg = localCfg
        self.mode = mode
        self.memoryMode = memoryMode
        self.codebooks = localCodebooks

        // 1. Extras (20.3 MB)
        let extrasFile = try SafetensorsFile(url: weightsDirectory.appending(path: "extras.safetensors"))
        var extras: [String: MLXArray] = [:]
        extras.reserveCapacity(extrasFile.tensors.count)
        for k in extrasFile.tensors.keys {
            extras[k] = try extrasFile.readMLXArray(k).asType(.float32)
        }
        eval(Array(extras.values))

        // 2. Spine (29.5 MB -> ~58 MB fp16 controllers + 8 tiny dynamic-conv projections)
        let spineFile = try SafetensorsFile(url: weightsDirectory.appending(path: "packed/ne/spine.safetensors"))
        let mxfp8Specs = try spineFile.decodeMetadataJSON([MXFP8Spec].self, key: "mxfp8")
        var spineMXFP8: [String: MLXArray] = [:]
        spineMXFP8.reserveCapacity(mxfp8Specs.count)
        for spec in mxfp8Specs {
            let vInfo = try spineFile.info(for: "\(spec.pfx).v")
            let vBytes = try spineFile.readBytes("\(spec.pfx).v")
            let sBytes = try spineFile.readBytes("\(spec.pfx).s")
            let wF16 = MajoranaBitCodec.dequantMXFP8ToFloat16(
                valuesU8: vBytes, scalesU8: sBytes, rows: vInfo.shape[0], cols: vInfo.shape[1]
            )
            spineMXFP8[spec.key] = MLXArray(wF16, vInfo.shape)
        }

        let spineTrellisSpecs = try spineFile.decodeMetadataJSON([MajoranaAttnLinear.EntrySpec].self, key: "trellis")
        var spineTrellis: [String: MLXArray] = [:]
        for spec in spineTrellisSpecs {
            let pfx = spec.pfx
            let rb = spec.m / 16, cb = spec.n / 16
            let trellisU16 = try spineFile.readUInt16s("\(pfx).trellis")
            let trellis = MLXArray(trellisU16, [trellisU16.count])
            let wg = try spineFile.readMLXArray("\(pfx).wave_gamma")
            let gmap = MajoranaKernels.waveMapU16(rb: rb, cb: cb)
            let hatR = MajoranaKernels.dequantV1400HatR(
                trellis: trellis, waveGamma: wg, gmap: gmap, v1STFull: codebooks.v1STFull, rb: rb, cb: cb
            )
            let su = MajoranaBitCodec.unpackSigns(try spineFile.readBytes("\(pfx).su_bits"), rows: 1, dim: spec.n).map { Float(Float16($0)) }
            let sv = MajoranaBitCodec.unpackSigns(try spineFile.readBytes("\(pfx).sv_bits"), rows: 1, dim: spec.m)
            let ws = try spineFile.readFloats("\(pfx).wscale")[0]
            let outSc = sv.map { Float(Float16($0 * ws)) }
            let h1 = MajoranaKernels.rotBlock(hatR, block: spec.rot_in) * MLXArray(su, [1, spec.n])
            let w = MajoranaKernels.rotBlock(h1.T, block: spec.rot_out).T * MLXArray(outSc, [spec.m, 1])
            spineTrellis[spec.key] = w
        }
        eval(Array(spineMXFP8.values) + Array(spineTrellis.values))

        // 3. Attention (144 projections: either pure packed v1_400 or GPU-decoded lossless q8 in <0.2s!)
        let attnFile = try SafetensorsFile(url: weightsDirectory.appending(path: "packed/ne/attn.safetensors"))
        let attnSpecs = try attnFile.decodeMetadataJSON([MajoranaAttnLinear.EntrySpec].self, key: "entries")
        var attnMap: [String: MajoranaAttnLinear] = [:]
        attnMap.reserveCapacity(attnSpecs.count)
        for spec in attnSpecs {
            attnMap[spec.key] = try MajoranaAttnLinear(file: attnFile, spec: spec, codebooks: codebooks, mode: mode)
        }
        Memory.clearCache()

        // 4. Mmap Embed + Unified Single-Launch LM Head
        self.embed = try MajoranaMmapEmbed(
            weightsDirectory: weightsDirectory, codebooks: localCodebooks,
            embedNormW: extras["model.llm.embed_norm.weight"]!, eps: localCfg.rmsNormEps
        )
        self.finalInQ = extras["model.llm.attn_res.output_query"]!
        self.finalNormW = extras["model.llm.norm.weight"]!
        self.crossQ = extras["model.llm.middle_cycle_cross_pass_queries"]!
        self.crossKVQ = extras["model.llm.middle_cycle_cross_pass_kv_queries"]!

        // 5. All 24 Packed MoE Layers (fused gate+up + down + fused Q/Rel/Gate q8)
        // In `.flashSplitOuter`, keep core L06..17 hot in RAM and stream outer L00..05 / L18..23 from zero-copy mmap NVMe!
        var builtLayers: [MajoranaLayer] = []
        builtLayers.reserveCapacity(localCfg.numHiddenLayers)
        for L in 0 ..< localCfg.numHiddenLayers {
            let isLoopCore = L >= localCfg.loopConfig.coreStart && L < localCfg.loopConfig.coreEnd
            let useColdSplit = (memoryMode == .flashSplitOuter) && !isLoopCore
            let layer = try autoreleasepool {
                try MajoranaLayer(
                    layerIndex: L, cfg: localCfg, weightsDir: weightsDirectory,
                    attnMap: &attnMap, spineMXFP8: spineMXFP8, spineTrellis: spineTrellis, extras: extras,
                    coldFlashSplit: useColdSplit
                )
            }
            builtLayers.append(layer)
        }
        self.layers = builtLayers
        self.lmHead = try MajoranaUnifiedLMHead(weightsDirectory: weightsDirectory, softcap: localCfg.finalLogitSoftcapping)
        Memory.clearCache()
        self.loadSeconds = CFAbsoluteTimeGetCurrent() - t0
    }

    public func makeCache() -> MajoranaCache {
        MajoranaCache(totalVisits: cfg.totalVisits, slidingWindow: cfg.slidingWindowSize)
    }

    public func forwardLastLogits(_ tokenIds: [Int], cache: MajoranaCache, profile: MajoranaLayer.StepProfile? = nil) -> MLXArray {
        let tE0 = profile != nil ? CFAbsoluteTimeGetCurrent() : 0
        var h = embed(tokenIds) // [1, T, 2304]
        if let profile { eval(h); profile.embedSec += CFAbsoluteTimeGetCurrent() - tE0 }
        let T = h.dim(1)
        let posIds = MLXArray(Int32(cache.seqLen) ..< Int32(cache.seqLen + T)).reshaped(1, T)
        var blockStates: [MLXArray] = []
        let lStart = cfg.loopConfig.coreStart, lEnd = cfg.loopConfig.coreEnd
        let nLoop = lEnd - lStart

        for i in 0 ..< lStart {
            let L = layers[i]
            let nextH = L(h, blockStates: blockStates, posIds: posIds, cache: cache, slot: i, codebooks: codebooks, profile: profile)
            if L.isBoundary { blockStates.append(h.asType(.float32)) }
            h = nextH
        }
        let preH = h
        let preBlocks = blockStates
        let numPre = preBlocks.count

        for i in lStart ..< lEnd {
            let L = layers[i]
            let nextH = L(h, blockStates: blockStates, posIds: posIds, cache: cache, slot: i, codebooks: codebooks, profile: profile)
            if L.isBoundary { blockStates.append(h.asType(.float32)) }
            h = nextH
        }

        for pIdx in 1 ..< cfg.loopConfig.numPasses {
            let prevBlocks = Array(blockStates.dropFirst(numPre + 1))
            let prevH = h
            h = preH
            blockStates = preBlocks
            let cacheOff = cfg.numHiddenLayers + (pIdx - 1) * nLoop - lStart
            for (li, i) in (lStart ..< lEnd).enumerated() {
                let L = layers[i]
                let qMsg = crossQ[(2 * li) ..< (2 * li + 1)]
                let mMsg = crossQ[(2 * li + 1) ..< (2 * li + 2)]
                let kMsg = crossKVQ[(2 * li) ..< (2 * li + 1)]
                let vMsg = crossKVQ[(2 * li + 1) ..< (2 * li + 2)]
                let msgs = MajoranaOps.blockAttnRes(
                    query: concatenated([qMsg, kMsg, vMsg, mMsg], axis: 0), blockStates: prevBlocks, partial: prevH
                )
                let nextH = L(h, blockStates: blockStates, posIds: posIds, cache: cache, slot: i + cacheOff, codebooks: codebooks, msgs: msgs, profile: profile)
                if L.isBoundary { blockStates.append(h.asType(.float32)) }
                h = nextH
            }
        }

        for i in lEnd ..< cfg.numHiddenLayers {
            let L = layers[i]
            let nextH = L(h, blockStates: blockStates, posIds: posIds, cache: cache, slot: i, codebooks: codebooks, profile: profile)
            if L.isBoundary { blockStates.append(h.asType(.float32)) }
            h = nextH
        }

        h = MajoranaOps.blockAttnRes(query: finalInQ, blockStates: blockStates, partial: h)[0]
        h = MajoranaOps.rmsNorm(h, weight: finalNormW, eps: cfg.rmsNormEps)
        cache.seqLen += T
        let tH0 = profile != nil ? CFAbsoluteTimeGetCurrent() : 0
        let logits = lmHead(h[0, T - 1, 0...], codebooks: codebooks)
        if let profile { eval(logits); profile.headSec += CFAbsoluteTimeGetCurrent() - tH0 }
        return logits
    }

    public func layerMemoryBreakdown() -> [LayerMemoryStats] {
        layers.map { L in
            LayerMemoryStats(
                layerIndex: L.layerIndex,
                isLoopCore: L.isLoop,
                trellisBytes: L.gateUpExperts.trellisBytes + L.downExperts.trellisBytes,
                v4Count: L.gateUpExperts.v4ExpertCount + L.downExperts.v4ExpertCount,
                v1Count: L.gateUpExperts.v1ExpertCount + L.downExperts.v1ExpertCount
            )
        }
    }
}
