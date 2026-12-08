import Foundation
import MLX
import os

/// Apple Silicon fused zero-spill Metal kernels and Sylvester/Paley-12 Block-FWHT
/// for `SyzygyResearch/Majorana-1` (`inkling_packed_v1`, 1.716 bpw Inkling-2-Mini).
public enum MajoranaKernels {
    private struct CachedArray: @unchecked Sendable { let value: MLXArray }
    private struct CachedKernel: @unchecked Sendable { let value: MLXFast.MLXFastKernel }

    public struct FWHTFactors: @unchecked Sendable {
        public let aScaled: MLXArray
        public let bT: MLXArray
        public let aDim: Int
        public let bDim: Int
    }

    private struct WaveMapKey: Hashable { let rb: Int; let cb: Int }

    private static let fwhtCache = OSAllocatedUnfairLock(initialState: [Int: FWHTFactors]())
    private static let waveCache = OSAllocatedUnfairLock(initialState: [WaveMapKey: CachedArray]())
    private static let metaCache = OSAllocatedUnfairLock(initialState: [[UInt32]: CachedArray]())
    private static let kernelCache = OSAllocatedUnfairLock(initialState: [String: CachedKernel]())

    // MARK: - Cached Metadata & Wave Maps

    static func metaU32(_ values: [UInt32]) -> MLXArray {
        if let hit = metaCache.withLock({ $0[values] }) { return hit.value }
        let arr = MLXArray(values)
        eval(arr)
        let box = CachedArray(value: arr)
        metaCache.withLock { $0[values] = box }
        return arr
    }

    public static func waveMapU16(rb: Int, cb: Int) -> MLXArray {
        let key = WaveMapKey(rb: rb, cb: cb)
        if let hit = waveCache.withLock({ $0[key] }) { return hit.value }
        let raw = MajoranaBitCodec.buildWaveMapU16(rb: rb, cb: cb)
        let arr = MLXArray(raw, [rb, cb])
        eval(arr)
        let box = CachedArray(value: arr)
        waveCache.withLock { $0[key] = box }
        return arr
    }

    // MARK: - Symmetric Orthogonal Block-FWHT (Sylvester + Paley-12)

    private static func hadamard12Matrix() -> [Float] {
        let chi: [Int: Double] = [0: 0, 1: 1, 2: -1, 3: -1, 4: 1]
        var C = [Double](repeating: 0, count: 36)
        for i in 1 ..< 6 {
            C[i] = 1.0
            C[i * 6] = 1.0
        }
        for i in 0 ..< 5 {
            for j in 0 ..< 5 {
                let d = ((i - j) % 5 + 5) % 5
                C[(i + 1) * 6 + (j + 1)] = chi[d]!
            }
        }
        let A: [[Double]] = [[1, 1], [1, -1]]
        let B: [[Double]] = [[1, -1], [-1, -1]]
        var out = [Float](repeating: 0, count: 144)
        for r in 0 ..< 6 {
            for c in 0 ..< 6 {
                let cv = C[r * 6 + c]
                let diag = (r == c) ? 1.0 : 0.0
                for ir in 0 ..< 2 {
                    for ic in 0 ..< 2 {
                        let val = cv * A[ir][ic] + diag * B[ir][ic]
                        out[(r * 2 + ir) * 12 + (c * 2 + ic)] = Float(val)
                    }
                }
            }
        }
        return out
    }

    private static func sylvesterMatrix(size: Int) -> [Float] {
        var cur = 1
        var h: [Double] = [1.0]
        while cur < size {
            let next = cur * 2
            var out = [Double](repeating: 0, count: next * next)
            for r in 0 ..< cur {
                for c in 0 ..< cur {
                    let v = h[r * cur + c]
                    out[r * next + c] = v
                    out[r * next + (c + cur)] = v
                    out[(r + cur) * next + c] = v
                    out[(r + cur) * next + (c + cur)] = -v
                }
            }
            h = out
            cur = next
        }
        return h.map(Float.init)
    }

    public static func fwhtFactors(block: Int) -> FWHTFactors {
        if let hit = fwhtCache.withLock({ $0[block] }) { return hit }
        let aDim: Int
        let bDim: Int
        let aVals: [Float]
        let bVals: [Float]
        if (block & (block - 1)) == 0 {
            let bits = Int(round(log2(Double(block))))
            aDim = 1 << (bits / 2)
            bDim = 1 << (bits - bits / 2)
            aVals = sylvesterMatrix(size: aDim)
            bVals = sylvesterMatrix(size: bDim)
        } else if block % 12 == 0, ((block / 12) & ((block / 12) - 1)) == 0 {
            aDim = 12
            bDim = block / 12
            aVals = hadamard12Matrix()
            bVals = sylvesterMatrix(size: bDim)
        } else {
            preconditionFailure("Unsupported Majorana-1 FWHT block size: \(block)")
        }
        let invSqrt = Float(1.0 / Double(block).squareRoot())
        let aScaled = MLXArray(aVals.map { $0 * invSqrt }, [aDim, aDim])
        let b = MLXArray(bVals, [bDim, bDim])
        let bT = contiguous(b.T)
        eval(aScaled, bT)
        let factors = FWHTFactors(aScaled: aScaled, bT: bT, aDim: aDim, bDim: bDim)
        fwhtCache.withLock { $0[block] = factors }
        return factors
    }

    /// Exact symmetric orthogonal block-FWHT along the last axis (`H = H^T`), with `1/sqrt(block)` folded into `aScaled`.
    public static func rotBlock(_ x: MLXArray, block: Int) -> MLXArray {
        let orig = x.shape
        let n = orig[orig.count - 1]
        let b = (block <= 0 || block == n) ? n : block
        let f = fwhtFactors(block: b)
        let xf = x.asType(.float32).reshaped(-1, f.aDim, f.bDim)
        let y = matmul(matmul(f.aScaled, xf), f.bT)
        return y.reshaped(orig)
    }

    // MARK: - Kernel 1: Zero-Spill Scalar `ulong` Unified Mixed-Rate Trellis Matvec

    private static let trellisMatvecV3Source = #"""
        const uint tid = thread_position_in_threadgroup.x;
        const uint tg = threadgroup_position_in_grid.x;
        const uint simd = simdgroup_index_in_threadgroup;
        const uint lane = thread_index_in_simdgroup;
        const uint lr = lane & 15u;
        const uint half_id = lane >> 4;
        const uint base_half = half_id << 4;

        const uint rb_total = meta[0];
        const uint cb_total = meta[1];
        const uint n_slots  = meta[2];
        const uint wave_stride = meta[3];
        const uint x_div = meta[4];

        threadgroup half tg_v1[512];
        for (uint i = tid; i < 512u; i += 128u) {
            tg_v1[i] = v1_tfull[i];
        }
        threadgroup_barrier(mem_flags::mem_threadgroup);

        const uint item = tg * 4u + simd;
        if (item >= n_slots * rb_total) return;

        const uint slot = item / rb_total;
        const uint rb   = item - slot * rb_total;
        const uint eid  = expert_ids[slot];

        const uint dbase = eid * 4u;
        const ulong base_u16 = (ulong)desc[dbase] | ((ulong)desc[dbase + 1u] << 32);
        const uint wpt = desc[dbase + 2u];
        const uint pcfg = desc[dbase + 3u];
        const uint kind = pcfg & 0xFu;
        const uint tbits = (pcfg >> 4) & 0xFFu;
        const uint lut_idx = (pcfg >> 12) & 0xFFu;

        const uint M = rb_total * 16u;
        const uint N = cb_total * 16u;
        const uint x_row = (x_div == 1u) ? slot : (slot / x_div);
        const device float* x_ptr = x_rot + (ulong)x_row * N;

        if (kind == 2u) {
            if (half_id == 0u) y[(ulong)slot * M + rb * 16u + lr] = 0.0f;
            return;
        }

        const device ushort* e_trellis = trellis_slab + base_u16;
        const device half* e_wg = wave_gamma + (ulong)eid * wave_stride;
        const device ushort* gm_row = gmap + (ulong)rb * cb_total;

        float acc = 0.0f;

        if (kind == 0u) {
            const device half4* lut4 = (const device half4*)(v4_luts + (ulong)lut_idx * 262144u);
            const uint b0 = (lr * 4u) * tbits;
            const uint ws = b0 >> 4;
            const uint bo0 = b0 & 15u;
            const uint i1 = (ws + 1u < wpt) ? (ws + 1u) : (ws + 1u - wpt);
            const uint i2 = (ws + 2u < wpt) ? (ws + 2u) : (ws + 2u - wpt);
            const uint i3 = (ws + 3u < wpt) ? (ws + 3u) : (ws + 3u - wpt);
            const uint sh0 = 48u - bo0;
            const uint sh1 = sh0 - tbits;
            const uint sh2 = sh1 - tbits;
            const uint sh3 = sh2 - tbits;

            for (uint c = half_id; c < cb_total; c += 2u) {
                const float xl = x_ptr[c * 16u + lr];
                const float gamma = (float)e_wg[gm_row[c]];
                const device ushort* tw = e_trellis + ((ulong)rb * cb_total + c) * wpt;

                const ulong bits64 =
                    ((ulong)tw[ws] << 48) | ((ulong)tw[i1] << 32) |
                    ((ulong)tw[i2] << 16) |  (ulong)tw[i3];

                const half4 w0 = lut4[(uint)((bits64 >> sh0) & 0xFFFFul)];
                const half4 w1 = lut4[(uint)((bits64 >> sh1) & 0xFFFFul)];
                const half4 w2 = lut4[(uint)((bits64 >> sh2) & 0xFFFFul)];
                const half4 w3 = lut4[(uint)((bits64 >> sh3) & 0xFFFFul)];

                float td = 0.0f;
                td = fma((float)w0.x, simd_shuffle(xl, base_half |  0u), td);
                td = fma((float)w0.y, simd_shuffle(xl, base_half |  1u), td);
                td = fma((float)w0.z, simd_shuffle(xl, base_half |  2u), td);
                td = fma((float)w0.w, simd_shuffle(xl, base_half |  3u), td);
                td = fma((float)w1.x, simd_shuffle(xl, base_half |  4u), td);
                td = fma((float)w1.y, simd_shuffle(xl, base_half |  5u), td);
                td = fma((float)w1.z, simd_shuffle(xl, base_half |  6u), td);
                td = fma((float)w1.w, simd_shuffle(xl, base_half |  7u), td);
                td = fma((float)w2.x, simd_shuffle(xl, base_half |  8u), td);
                td = fma((float)w2.y, simd_shuffle(xl, base_half |  9u), td);
                td = fma((float)w2.z, simd_shuffle(xl, base_half | 10u), td);
                td = fma((float)w2.w, simd_shuffle(xl, base_half | 11u), td);
                td = fma((float)w3.x, simd_shuffle(xl, base_half | 12u), td);
                td = fma((float)w3.y, simd_shuffle(xl, base_half | 13u), td);
                td = fma((float)w3.z, simd_shuffle(xl, base_half | 14u), td);
                td = fma((float)w3.w, simd_shuffle(xl, base_half | 15u), td);
                acc = fma(td, gamma, acc);
            }
        } else if (tbits == 2u) {
            const threadgroup half* tfull = tg_v1 + lut_idx * 128u;
            const uint ws = lr * 2u;
            const uint ww = (ws + 2u == wpt) ? 0u : (ws + 2u);
            for (uint c = half_id; c < cb_total; c += 2u) {
                const float xl = x_ptr[c * 16u + lr];
                const float gamma = (float)e_wg[gm_row[c]];
                const device ushort* tw = e_trellis + ((ulong)rb * cb_total + c) * wpt;
                ulong b64 = ((ulong)tw[ws] << 48) | ((ulong)tw[ws + 1u] << 32) | ((ulong)tw[ww] << 16);
                float td = 0.0f;
                #pragma unroll
                for (uint j = 0u; j < 16u; j++) {
                    const uint st = (uint)(b64 >> 48);
                    b64 <<= 2;
                    const uint idx = (((st * 0x7AE6u) & 0xFFFFu) >> 10) + (((st * 0xC8B3u) & 0xFFFFu) >> 10);
                    td = fma((float)tfull[idx], simd_shuffle(xl, base_half | j), td);
                }
                acc = fma(td, gamma, acc);
            }
        } else if (tbits == 3u) {
            const threadgroup half* tfull = tg_v1 + lut_idx * 128u;
            const uint ws = lr * 3u;
            const uint ww = (ws + 3u == wpt) ? 0u : (ws + 3u);
            for (uint c = half_id; c < cb_total; c += 2u) {
                const float xl = x_ptr[c * 16u + lr];
                const float gamma = (float)e_wg[gm_row[c]];
                const device ushort* tw = e_trellis + ((ulong)rb * cb_total + c) * wpt;
                ulong b64 = ((ulong)tw[ws] << 48) | ((ulong)tw[ws + 1u] << 32) | ((ulong)tw[ws + 2u] << 16) | (ulong)tw[ww];
                float td = 0.0f;
                #pragma unroll
                for (uint j = 0u; j < 16u; j++) {
                    const uint st = (uint)(b64 >> 48);
                    b64 <<= 3;
                    const uint idx = (((st * 0x7474u) & 0xFFFFu) >> 10) + (((st * 0xAB1Du) & 0xFFFFu) >> 10);
                    td = fma((float)tfull[idx], simd_shuffle(xl, base_half | j), td);
                }
                acc = fma(td, gamma, acc);
            }
        } else {
            const threadgroup half* tfull = tg_v1 + lut_idx * 128u;
            const uint ws = lr * 4u;
            const uint ww = (ws + 4u == wpt) ? 0u : (ws + 4u);
            for (uint c = half_id; c < cb_total; c += 2u) {
                const float xl = x_ptr[c * 16u + lr];
                const float gamma = (float)e_wg[gm_row[c]];
                const device ushort* tw = e_trellis + ((ulong)rb * cb_total + c) * wpt;
                ulong hi = ((ulong)tw[ws] << 48) | ((ulong)tw[ws + 1u] << 32) | ((ulong)tw[ws + 2u] << 16) | (ulong)tw[ws + 3u];
                ulong lo = (ulong)tw[ww];
                float td = 0.0f;
                #pragma unroll
                for (uint j = 0u; j < 12u; j++) {
                    const uint st = (uint)(hi >> 48);
                    hi <<= 4;
                    const uint idx = (((st * 0x6A78u) & 0xFFFFu) >> 10) + (((st * 0x85CFu) & 0xFFFFu) >> 10);
                    td = fma((float)tfull[idx], simd_shuffle(xl, base_half | j), td);
                }
                hi |= (lo << 32);
                #pragma unroll
                for (uint j = 12u; j < 16u; j++) {
                    const uint st = (uint)(hi >> 48);
                    hi <<= 4;
                    const uint idx = (((st * 0x6A78u) & 0xFFFFu) >> 10) + (((st * 0x85CFu) & 0xFFFFu) >> 10);
                    td = fma((float)tfull[idx], simd_shuffle(xl, base_half | j), td);
                }
                acc = fma(td, gamma, acc);
            }
        }

        acc += simd_shuffle_xor(acc, 16u);
        if (half_id == 0u) {
            y[(ulong)slot * M + rb * 16u + lr] = acc;
        }
    """#

    // MARK: - Kernel 2: Load-Time GPU `v1_400` Dequantizer (144 Attention Matrices in <0.2s!)

    private static let dequantV1400Source = #"""
        const uint tid = thread_position_in_threadgroup.x;
        const uint tile_id = threadgroup_position_in_grid.x;
        const uint rb_total = meta[0];
        const uint cb_total = meta[1];
        if (tile_id >= rb_total * cb_total) return;

        threadgroup half tg_tfull[128];
        if (tid < 128u) {
            tg_tfull[tid] = v1_s_tfull[3u * 128u + tid];
        }
        threadgroup_barrier(mem_flags::mem_threadgroup);

        // 16 threads per tile (tid 0..15 = local row lr); each thread unpacks its 16 columns
        if (tid >= 16u) return;
        const uint lr = tid;
        const uint rb = tile_id / cb_total;
        const uint cb = tile_id - rb * cb_total;
        const uint N = cb_total * 16u;
        const float gamma = (float)wave_gamma[gmap[tile_id]];
        const device ushort* tw = trellis + (ulong)tile_id * 64u;

        const uint ws = lr * 4u;
        const uint ww = (ws + 4u == 64u) ? 0u : (ws + 4u);
        ulong hi = ((ulong)tw[ws] << 48) | ((ulong)tw[ws + 1u] << 32) | ((ulong)tw[ws + 2u] << 16) | (ulong)tw[ws + 3u];
        ulong lo = (ulong)tw[ww];

        device float* out_row = hat_r + (ulong)(rb * 16u + lr) * N + cb * 16u;
        #pragma unroll
        for (uint j = 0u; j < 12u; j++) {
            const uint st = (uint)(hi >> 48);
            hi <<= 4;
            const uint idx = (((st * 0x6A78u) & 0xFFFFu) >> 10) + (((st * 0x85CFu) & 0xFFFFu) >> 10);
            out_row[j] = (float)tg_tfull[idx] * gamma;
        }
        hi |= (lo << 32);
        #pragma unroll
        for (uint j = 12u; j < 16u; j++) {
            const uint st = (uint)(hi >> 48);
            hi <<= 4;
            const uint idx = (((st * 0x6A78u) & 0xFFFFu) >> 10) + (((st * 0x85CFu) & 0xFFFFu) >> 10);
            out_row[j] = (float)tg_tfull[idx] * gamma;
        }
    """#

    // MARK: - Kernel 3: Single-Launch Unified Packed LM Head (200,000 Rows, Zero Multi-Pass Add!)

    private static let lmHeadUnifiedSource = #"""
        const uint tid = thread_position_in_threadgroup.x;
        const uint tg = threadgroup_position_in_grid.x;
        const uint simd = simdgroup_index_in_threadgroup;
        const uint lane = thread_index_in_simdgroup;
        const uint lr = lane & 15u;
        const uint half_id = lane >> 4;
        const uint base_half = half_id << 4;

        const uint n_groups = meta[0]; // 12500

        // Cache v1_s_tfull [4, 128] (1 KB) + col_gammas [3, 144] (864 bytes) in threadgroup SRAM!
        threadgroup half tg_tfull[512];
        for (uint i = tid; i < 512u; i += 128u) {
            tg_tfull[i] = v1_s_tfull[i];
        }
        threadgroup half tg_cg[432];
        for (uint i = tid; i < 432u; i += 128u) {
            tg_cg[i] = col_gammas[i];
        }
        threadgroup_barrier(mem_flags::mem_threadgroup);

        const uint gi = tg * 4u + simd;
        if (gi >= n_groups) return;

        // group_desc[gi] = [offset_u16_lo, offset_u16_hi, K]
        const uint dbase = gi * 3u;
        const ulong base_u16 = (ulong)group_desc[dbase] | ((ulong)group_desc[dbase + 1u] << 32);
        const uint K = group_desc[dbase + 2u];
        const uint wpt = K * 16u;

        const threadgroup half* tfull = tg_tfull + (K - 1u) * 128u;
        const threadgroup half* cg_row = tg_cg + (K - 2u) * 144u;

        const uint sorted_row = gi * 16u + lr;
        const uint ws = lr * K;
        const uint ww = (ws + K == wpt) ? 0u : (ws + K);
        const device ushort* grp_pk = pk_slab + base_u16;

        const uint orig_tok = (uint)active_order[sorted_row];
        const float lo_v = (float)hgs_lo[orig_tok];
        const float span = (float)hgs_hi[orig_tok] - lo_v;
        const float sv = (float)sv_f16[sorted_row];

        float total = 0.0f;
        for (uint blk = 0u; blk < 9u; blk++) {
            float blk_acc = 0.0f;
            const uint c_start = blk * 16u;
            for (uint lc = half_id; lc < 16u; lc += 2u) {
                const uint c = c_start + lc;
                const float xl = x_rot[c * 16u + lr];
                const float cg = max((float)cg_row[c], 1e-7f);
                const device ushort* tw = grp_pk + (ulong)c * wpt;
                float td = 0.0f;

                if (K == 2u) {
                    ulong b64 = ((ulong)tw[ws] << 48) | ((ulong)tw[ws + 1u] << 32) | ((ulong)tw[ww] << 16);
                    #pragma unroll
                    for (uint j = 0u; j < 16u; j++) {
                        const uint st = (uint)(b64 >> 48);
                        b64 <<= 2;
                        const uint idx = (((st * 0x7AE6u) & 0xFFFFu) >> 10) + (((st * 0xC8B3u) & 0xFFFFu) >> 10);
                        td = fma((float)tfull[idx], simd_shuffle(xl, base_half | j), td);
                    }
                } else if (K == 3u) {
                    ulong b64 = ((ulong)tw[ws] << 48) | ((ulong)tw[ws + 1u] << 32) | ((ulong)tw[ws + 2u] << 16) | (ulong)tw[ww];
                    #pragma unroll
                    for (uint j = 0u; j < 16u; j++) {
                        const uint st = (uint)(b64 >> 48);
                        b64 <<= 3;
                        const uint idx = (((st * 0x7474u) & 0xFFFFu) >> 10) + (((st * 0xAB1Du) & 0xFFFFu) >> 10);
                        td = fma((float)tfull[idx], simd_shuffle(xl, base_half | j), td);
                    }
                } else {
                    ulong hi = ((ulong)tw[ws] << 48) | ((ulong)tw[ws + 1u] << 32) | ((ulong)tw[ws + 2u] << 16) | (ulong)tw[ws + 3u];
                    ulong lo = (ulong)tw[ww];
                    #pragma unroll
                    for (uint j = 0u; j < 12u; j++) {
                        const uint st = (uint)(hi >> 48);
                        hi <<= 4;
                        const uint idx = (((st * 0x6A78u) & 0xFFFFu) >> 10) + (((st * 0x85CFu) & 0xFFFFu) >> 10);
                        td = fma((float)tfull[idx], simd_shuffle(xl, base_half | j), td);
                    }
                    hi |= (lo << 32);
                    #pragma unroll
                    for (uint j = 12u; j < 16u; j++) {
                        const uint st = (uint)(hi >> 48);
                        hi <<= 4;
                        const uint idx = (((st * 0x6A78u) & 0xFFFFu) >> 10) + (((st * 0x85CFu) & 0xFFFFu) >> 10);
                        td = fma((float)tfull[idx], simd_shuffle(xl, base_half | j), td);
                    }
                }
                blk_acc = fma(td, cg, blk_acc);
            }
            blk_acc += simd_shuffle_xor(blk_acc, 16u);
            if (half_id == 0u) {
                const float u = (float)hgs_u8[(ulong)orig_tok * 9u + blk];
                const float gq = (span < 1e-12f) ? lo_v : (lo_v + (u / 255.0f) * span);
                total = fma(blk_acc, gq, total);
            }
        }
        if (half_id == 0u) {
            out_logits[orig_tok] = total * sv;
        }
    """#

    // MARK: - Kernel 4: Fused Register/SRAM Scale + Paley-12 Block-FWHT (`H_384` / `H_768`)

    private static let fwht12ScaleSource = #"""
        const uint c = thread_position_in_threadgroup.x;
        const uint tg = threadgroup_position_in_grid.x;
        const uint lane = thread_index_in_simdgroup;

        const uint n_slots = meta[0];
        const uint x_rows  = meta[1];
        const uint D       = meta[2];
        const uint B       = meta[3]; // 32 (block=384) or 64 (block=768)
        const uint n_blk   = meta[4];
        const uint preMode = meta[5]; // 1 = scale before FWHT (su), 0 = scale after FWHT (svWs)

        threadgroup float tg_h12[144];
        for (uint i = c; i < 144u; i += B) {
            tg_h12[i] = h12_scaled[i];
        }
        threadgroup float tg_swap[768];
        threadgroup_barrier(mem_flags::mem_threadgroup);

        if (tg >= n_slots * n_blk) return;
        const uint slot = tg / n_blk;
        const uint blk  = tg - slot * n_blk;
        const uint eid  = expert_ids[slot];
        const uint x_row = (x_rows == 1u) ? 0u : slot;
        const uint base_col = blk * (12u * B) + c;

        float v[12];
        #pragma unroll
        for (uint r = 0u; r < 12u; r++) {
            const uint col = base_col + r * B;
            float val = x[(ulong)x_row * D + col];
            if (preMode == 1u) {
                val *= (float)scale_bank[(ulong)eid * D + col];
            }
            v[r] = val;
        }

        float o[12];
        #pragma unroll
        for (uint r = 0u; r < 12u; r++) {
            float acc = 0.0f;
            #pragma unroll
            for (uint k = 0u; k < 12u; k++) {
                acc = fma(tg_h12[r * 12u + k], v[k], acc);
            }
            // In-warp Sylvester H_32 butterfly (5 shuffles, zero barriers!)
            #pragma unroll
            for (uint s = 1u; s < 32u; s <<= 1u) {
                const float peer = simd_shuffle_xor(acc, s);
                acc = ((lane & s) == 0u) ? (acc + peer) : (peer - acc);
            }
            o[r] = acc;
        }

        if (B == 64u) {
            #pragma unroll
            for (uint r = 0u; r < 12u; r++) {
                tg_swap[r * 64u + c] = o[r];
            }
            threadgroup_barrier(mem_flags::mem_threadgroup);
            const uint peer_c = c ^ 32u;
            const bool is_lo = (c & 32u) == 0u;
            #pragma unroll
            for (uint r = 0u; r < 12u; r++) {
                const float peer = tg_swap[r * 64u + peer_c];
                o[r] = is_lo ? (o[r] + peer) : (peer - o[r]);
            }
        }

        #pragma unroll
        for (uint r = 0u; r < 12u; r++) {
            const uint col = base_col + r * B;
            float val = o[r];
            if (preMode == 0u) {
                val *= (float)scale_bank[(ulong)eid * D + col];
            }
            out[(ulong)slot * D + col] = val;
        }
    """#

    private static func getOrCreateKernel(_ name: String, factory: () -> MLXFast.MLXFastKernel) -> MLXFast.MLXFastKernel {
        if let hit = kernelCache.withLock({ $0[name] }) { return hit.value }
        let kern = factory()
        let box = CachedKernel(value: kern)
        kernelCache.withLock { $0[name] = box }
        return kern
    }

    static func trellisMatvec(
        xRot: MLXArray, trellisSlab: MLXArray, waveGamma: MLXArray, gmap: MLXArray,
        v4Luts: MLXArray, v1TFull: MLXArray, desc: MLXArray, expertIds: MLXArray,
        rb: Int, cb: Int, nSlots: Int, waveStride: Int, xDiv: Int = 1
    ) -> MLXArray {
        let kern = getOrCreateKernel("majorana_trellis_matvec_v3") {
            MLXFast.metalKernel(
                name: "majorana_trellis_matvec_v3",
                inputNames: ["x_rot", "trellis_slab", "wave_gamma", "gmap", "v4_luts", "v1_tfull", "desc", "expert_ids", "meta"],
                outputNames: ["y"],
                source: trellisMatvecV3Source
            )
        }
        let meta = metaU32([UInt32(rb), UInt32(cb), UInt32(nSlots), UInt32(waveStride), UInt32(xDiv)])
        let nTG = (nSlots * rb + 3) / 4
        return kern(
            [xRot, trellisSlab, waveGamma, gmap, v4Luts, v1TFull, desc, expertIds, meta],
            grid: (nTG * 128, 1, 1),
            threadGroup: (128, 1, 1),
            outputShapes: [[nSlots, rb * 16]],
            outputDTypes: [.float32]
        )[0]
    }

    /// Decodes a `v1_400` attention/spine trellis matrix directly on Apple GPU into `[M, N]` Float32.
    static func dequantV1400HatR(
        trellis: MLXArray, waveGamma: MLXArray, gmap: MLXArray, v1STFull: MLXArray, rb: Int, cb: Int
    ) -> MLXArray {
        let kern = getOrCreateKernel("majorana_dequant_v1_400") {
            MLXFast.metalKernel(
                name: "majorana_dequant_v1_400",
                inputNames: ["trellis", "wave_gamma", "gmap", "v1_s_tfull", "meta"],
                outputNames: ["hat_r"],
                source: dequantV1400Source
            )
        }
        let meta = metaU32([UInt32(rb), UInt32(cb)])
        let numTiles = rb * cb
        return kern(
            [trellis, waveGamma.reshaped(-1), gmap.reshaped(-1), v1STFull, meta],
            grid: (numTiles * 128, 1, 1),
            threadGroup: (128, 1, 1),
            outputShapes: [[rb * 16, cb * 16]],
            outputDTypes: [.float32]
        )[0]
    }

    /// Runs the entire 200,000-row packed LM head in ONE single Metal dispatch (zero multi-buffer adds!).
    static func lmHeadUnified(
        xRot: MLXArray, pkSlab: MLXArray, colGammas: MLXArray, groupDesc: MLXArray,
        activeOrder: MLXArray, svF16: MLXArray, hgsU8: MLXArray, hgsLo: MLXArray, hgsHi: MLXArray,
        v1STFull: MLXArray, nGroups: Int, vocabBase: Int
    ) -> MLXArray {
        let kern = getOrCreateKernel("majorana_lm_head_unified") {
            MLXFast.metalKernel(
                name: "majorana_lm_head_unified",
                inputNames: ["x_rot", "pk_slab", "col_gammas", "group_desc", "active_order", "sv_f16", "hgs_u8", "hgs_lo", "hgs_hi", "v1_s_tfull", "meta"],
                outputNames: ["out_logits"],
                source: lmHeadUnifiedSource
            )
        }
        let meta = metaU32([UInt32(nGroups)])
        let nTG = (nGroups + 3) / 4
        return kern(
            [xRot, pkSlab, colGammas, groupDesc, activeOrder, svF16, hgsU8, hgsLo, hgsHi, v1STFull, meta],
            grid: (nTG * 128, 1, 1),
            threadGroup: (128, 1, 1),
            outputShapes: [[vocabBase]],
            outputDTypes: [.float32]
        )[0]
    }

    /// Fused scale + Paley-12 Block-FWHT (`block` = 384 or 768) in 1 Metal dispatch!
    /// - `preScale == true`: `rotBlock(x * scaleBank[expertIds])`
    /// - `preScale == false`: `rotBlock(x) * scaleBank[expertIds]`
    public static func fwht12Scale(
        x: MLXArray, scaleBank: MLXArray, expertIds: MLXArray, block: Int, preScale: Bool
    ) -> MLXArray {
        precondition(block == 384 || block == 768, "fwht12Scale supports block=384 or 768")
        let kern = getOrCreateKernel("majorana_fwht12_scale") {
            MLXFast.metalKernel(
                name: "majorana_fwht12_scale",
                inputNames: ["x", "scale_bank", "expert_ids", "h12_scaled", "meta"],
                outputNames: ["out"],
                source: fwht12ScaleSource
            )
        }
        let nSlots = expertIds.dim(0)
        let xRows = x.dim(0)
        let d = x.dim(1)
        let bDim = block / 12 // 32 or 64
        let nBlk = d / block
        let f = fwhtFactors(block: block)
        let meta = metaU32([UInt32(nSlots), UInt32(xRows), UInt32(d), UInt32(bDim), UInt32(nBlk), preScale ? 1 : 0])
        return kern(
            [x.asType(.float32), scaleBank, expertIds, f.aScaled.reshaped(-1), meta],
            grid: (nSlots * nBlk * bDim, 1, 1),
            threadGroup: (bDim, 1, 1),
            outputShapes: [[nSlots, d]],
            outputDTypes: [.float32]
        )[0]
    }
}
