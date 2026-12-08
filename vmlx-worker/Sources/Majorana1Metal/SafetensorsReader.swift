import Foundation
import MLX

/// Errors thrown while loading or validating an `inkling_packed_v1` Majorana-1 checkpoint.
public enum MajoranaLoadError: Error, LocalizedError, Sendable {
    case invalidHeader(String)
    case missingMetadata(String)
    case missingTensor(String)
    case unsupportedDType(String, String)
    case invalidShape(String, [Int])

    public var errorDescription: String? {
        switch self {
        case .invalidHeader(let msg): "Invalid safetensors header: \(msg)"
        case .missingMetadata(let key): "Missing safetensors metadata key: \(key)"
        case .missingTensor(let key): "Missing tensor in safetensors file: \(key)"
        case .unsupportedDType(let key, let dt): "Unsupported safetensors dtype \(dt) for \(key)"
        case .invalidShape(let key, let shape): "Unexpected shape \(shape) for \(key)"
        }
    }
}

/// Zero-copy memory-mapped `.safetensors` reader supporting arbitrary `__metadata__`
/// and raw typed byte slices (including `F8_E4M3`, `BF16`, `F16`, `F32`, `I16`, `U8`, `I32`).
public final class SafetensorsFile: Sendable {
    public struct TensorInfo: Sendable {
        public let dtype: String
        public let shape: [Int]
        public let byteStart: Int
        public let byteEnd: Int
        public var byteCount: Int { byteEnd - byteStart }
        public var elementCount: Int { shape.reduce(1, *) }
    }

    public let url: URL
    public let data: Data
    public let metadata: [String: String]
    public let tensors: [String: TensorInfo]

    public init(url: URL) throws {
        self.url = url
        let mapped = try Data(contentsOf: url, options: .alwaysMapped)
        guard mapped.count >= 8 else {
            throw MajoranaLoadError.invalidHeader("\(url.lastPathComponent) is truncated")
        }
        let headerLen = mapped.withUnsafeBytes { raw in
            Int(UInt64(littleEndian: raw.loadUnaligned(fromByteOffset: 0, as: UInt64.self)))
        }
        let dataBase = 8 + headerLen
        guard headerLen > 0, dataBase <= mapped.count else {
            throw MajoranaLoadError.invalidHeader("\(url.lastPathComponent) header length \(headerLen) out of bounds")
        }
        let headerSlice = mapped.subdata(in: 8 ..< dataBase)
        guard let root = try JSONSerialization.jsonObject(with: headerSlice) as? [String: Any] else {
            throw MajoranaLoadError.invalidHeader("\(url.lastPathComponent) JSON header is not an object")
        }

        var meta: [String: String] = [:]
        if let rawMeta = root["__metadata__"] as? [String: Any] {
            for (k, v) in rawMeta {
                if let s = v as? String { meta[k] = s }
            }
        }
        var infos: [String: TensorInfo] = [:]
        infos.reserveCapacity(root.count)
        for (k, v) in root where k != "__metadata__" {
            guard let dict = v as? [String: Any],
                  let dtype = dict["dtype"] as? String,
                  let shape = dict["shape"] as? [Int],
                  let offsets = dict["data_offsets"] as? [Int],
                  offsets.count == 2 else { continue }
            infos[k] = TensorInfo(
                dtype: dtype,
                shape: shape,
                byteStart: dataBase + offsets[0],
                byteEnd: dataBase + offsets[1]
            )
        }
        self.data = mapped
        self.metadata = meta
        self.tensors = infos
    }

    public func info(for key: String) throws -> TensorInfo {
        guard let t = tensors[key] else { throw MajoranaLoadError.missingTensor("\(url.lastPathComponent)::\(key)") }
        return t
    }

    public func hasTensor(_ key: String) -> Bool { tensors[key] != nil }

    public func metadataString(_ key: String) throws -> String {
        guard let v = metadata[key] else { throw MajoranaLoadError.missingMetadata("\(url.lastPathComponent)::\(key)") }
        return v
    }

    public func decodeMetadataJSON<T: Decodable>(_ type: T.Type, key: String) throws -> T {
        let raw = try metadataString(key)
        return try JSONDecoder().decode(T.self, from: Data(raw.utf8))
    }

    /// Reads raw bytes of a tensor into a typed host array.
    public func readBytes(_ key: String) throws -> [UInt8] {
        let t = try info(for: key)
        var out = [UInt8](repeating: 0, count: t.byteCount)
        data.copyBytes(to: &out, from: t.byteStart ..< t.byteEnd)
        return out
    }

    public func readUInt16s(_ key: String) throws -> [UInt16] {
        let t = try info(for: key)
        let count = t.byteCount / 2
        return [UInt16](unsafeUninitializedCapacity: count) { buf, initializedCount in
            data.withUnsafeBytes { raw in
                guard let base = raw.baseAddress else { return }
                memcpy(buf.baseAddress!, base.advanced(by: t.byteStart), count * 2)
            }
            initializedCount = count
        }
    }

    public func readInt32s(_ key: String) throws -> [Int32] {
        let t = try info(for: key)
        let count = t.byteCount / 4
        return [Int32](unsafeUninitializedCapacity: count) { buf, initializedCount in
            data.withUnsafeBytes { raw in
                guard let base = raw.baseAddress else { return }
                memcpy(buf.baseAddress!, base.advanced(by: t.byteStart), count * 4)
            }
            initializedCount = count
        }
    }

    public func readFloats(_ key: String) throws -> [Float] {
        let t = try info(for: key)
        switch t.dtype {
        case "F32":
            let count = t.elementCount
            return [Float](unsafeUninitializedCapacity: count) { buf, initializedCount in
                data.withUnsafeBytes { raw in
                    guard let base = raw.baseAddress else { return }
                    memcpy(buf.baseAddress!, base.advanced(by: t.byteStart), count * 4)
                }
                initializedCount = count
            }
        case "F16":
            let u16 = try readUInt16s(key)
            return u16.map { Float(Float16(bitPattern: $0)) }
        case "BF16":
            let u16 = try readUInt16s(key)
            return u16.map { Float(bitPattern: UInt32($0) << 16) }
        default:
            throw MajoranaLoadError.unsupportedDType(key, t.dtype)
        }
    }

    public func readFloat16s(_ key: String) throws -> [Float16] {
        let t = try info(for: key)
        switch t.dtype {
        case "F16":
            let count = t.elementCount
            return [Float16](unsafeUninitializedCapacity: count) { buf, initializedCount in
                data.withUnsafeBytes { raw in
                    guard let base = raw.baseAddress else { return }
                    memcpy(buf.baseAddress!, base.advanced(by: t.byteStart), count * 2)
                }
                initializedCount = count
            }
        case "BF16":
            let u16 = try readUInt16s(key)
            return u16.map { Float16(Float(bitPattern: UInt32($0) << 16)) }
        case "F32":
            return try readFloats(key).map(Float16.init)
        default:
            throw MajoranaLoadError.unsupportedDType(key, t.dtype)
        }
    }

    /// Loads a tensor directly into an `MLXArray`, preserving its native MLX dtype.
    public func readMLXArray(_ key: String) throws -> MLXArray {
        let t = try info(for: key)
        let slice = data.subdata(in: t.byteStart ..< t.byteEnd)
        let shape = t.shape.isEmpty ? [1] : t.shape
        switch t.dtype {
        case "F32":
            return MLXArray(slice, shape, type: Float.self)
        case "F16":
            return MLXArray(slice, shape, type: Float16.self)
        case "BF16":
            let floats = try readFloats(key)
            return MLXArray(floats, shape)
        case "U8":
            return MLXArray(slice, shape, type: UInt8.self)
        case "I16":
            return MLXArray(slice, shape, type: UInt16.self)
        case "U16":
            return MLXArray(slice, shape, type: UInt16.self)
        case "I32":
            return MLXArray(slice, shape, type: Int32.self)
        default:
            throw MajoranaLoadError.unsupportedDType(key, t.dtype)
        }
    }
}

// MARK: - Low-Bit Format Decoders (Pure Swift, Zero Python/PyTorch)

/// Exact numeric decoders matching `SyzygyResearch/Majorana-1/decode.py`.
public enum MajoranaBitCodec {
    public static let s1Coeffs: [Int: (UInt32, UInt32)] = [
        1: (0x9097, 0x97AE),
        2: (0x7AE6, 0xC8B3),
        3: (0x7474, 0xAB1D),
        4: (0x6A78, 0x85CF),
    ]

    public static let fp4MagnitudeLUT: [Float] = [0.0, 0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0]

    /// Precomputed 256-entry `float8_e4m3fn` → `Float` lookup table (exact IEEE/OCP FP8 E4M3FN).
    public static let e4m3LUT: [Float] = {
        var lut = [Float](repeating: 0, count: 256)
        for byte in 0 ..< 256 {
            let sign: Float = (byte & 0x80) != 0 ? -1.0 : 1.0
            let exp = (byte >> 3) & 0x0F
            let man = byte & 0x07
            if exp == 0x0F && man == 0x07 {
                lut[byte] = .nan
            } else if exp == 0 {
                lut[byte] = sign * Float(man) * Float(pow(2.0, -9.0))
            } else {
                lut[byte] = sign * (1.0 + Float(man) / 8.0) * Float(pow(2.0, Double(exp - 7)))
            }
        }
        return lut
    }()

    /// Decodes a 64-byte `e2m5` seed table into the symmetric 127-entry `t_full` padded to 128 Float16s.
    public static func decodeE2M5TFullPadded(_ tlo: [UInt8], scale: Double = 2.0) -> [Float16] {
        var lo = [Float](repeating: 0, count: tlo.count)
        for i in 0 ..< tlo.count {
            let u = Int(tlo[i])
            let neg = (u & 0x80) != 0
            let mag = u & 0x7F
            let e = mag >> 5
            let m = mag & 31
            var val: Double = e == 0
                ? Double(m) / 32.0
                : (1.0 + Double(m) / 32.0) * pow(2.0, Double(e - 1))
            if neg { val = -val }
            lo[i] = Float(val / scale)
        }
        var out = [Float16](repeating: 0, count: 128)
        for i in 0 ..< lo.count {
            out[i] = Float16(lo[i])
        }
        // Mirror lo[0 ..< count-1] reversed and negated
        let mirrorCount = lo.count - 1
        for i in 0 ..< mirrorCount {
            out[lo.count + i] = Float16(-lo[mirrorCount - 1 - i])
        }
        return out
    }

    /// Builds the full 65,536-entry `v1` LUT on CPU for mmap embedding row decoding.
    public static func buildV1HostLUT(tlo: [UInt8], k: Int) -> [Float] {
        let tFull = decodeE2M5TFullPadded(tlo).map(Float.init)
        let (a0, a1) = s1Coeffs[k]!
        var lut = [Float](repeating: 0, count: 65_536)
        for q in 0 ..< 65_536 {
            let qu = UInt32(q)
            let x0 = Int(((qu &* a0) & 0xFFFF) >> 10)
            let x1 = Int(((qu &* a1) & 0xFFFF) >> 10)
            lut[q] = tFull[x0 + x1]
        }
        return lut
    }

    /// Unpacks MSB-first bit-packed sign rows (`[rows, ceil(dim/8)]` UInt8) into `+1.0` / `-1.0` floats.
    public static func unpackSigns(_ bits: [UInt8], rows: Int, dim: Int) -> [Float] {
        let bytesPerRow = (dim + 7) / 8
        var out = [Float](repeating: 0, count: rows * dim)
        for r in 0 ..< rows {
            let rowSrc = r * bytesPerRow
            let rowDst = r * dim
            for c in 0 ..< dim {
                let b = bits[rowSrc + (c >> 3)]
                let bit = (b >> (7 - (c & 7))) & 1
                out[rowDst + c] = bit != 0 ? 1.0 : -1.0
            }
        }
        return out
    }

    /// Exact dequantization of `u8` affine vector (`lo + (q / 255) * (hi - lo)`).
    public static func dequantU8(_ q: [UInt8], lo: Float, hi: Float) -> [Float] {
        let span = hi - lo
        if span < 1e-12 {
            return [Float](repeating: lo, count: q.count)
        }
        let inv255 = span / 255.0
        return q.map { lo + Float($0) * inv255 }
    }

    /// Decodes MXFP8 (`F8_E4M3` values + `U8` E8M0 block=32 scales) directly into `[Float16]` (used for 29.5 MB spine controllers).
    public static func dequantMXFP8ToFloat16(valuesU8: [UInt8], scalesU8: [UInt8], rows: Int, cols: Int, block: Int = 32) -> [Float16] {
        let blocksPerRow = cols / block
        var out = [Float16](repeating: 0, count: rows * cols)
        let e4m3 = e4m3LUT
        for r in 0 ..< rows {
            let vRow = r * cols
            let sRow = r * blocksPerRow
            for b in 0 ..< blocksPerRow {
                let expBits = Int(scalesU8[sRow + b]) - 127
                let scale = Float(ldexp(1.0, expBits))
                let base = vRow + b * block
                for i in 0 ..< block {
                    out[base + i] = Float16(e4m3[Int(valuesU8[base + i])] * scale)
                }
            }
        }
        return out
    }

    /// Decodes one rare NVFP4 expert override (`8 / 9216` total) into `[Float16]`.
    public static func dequantFP4ToFloat16(
        codesU8: [UInt8], scalesU8: [UInt8], amax: [Float], mult: [Float]?, rows: Int, cols: Int
    ) -> [Float16] {
        let packedCols = cols / 2
        let scaleCols = cols / 16
        let e4m3 = e4m3LUT
        let fp4 = fp4MagnitudeLUT
        var out = [Float16](repeating: 0, count: rows * cols)
        let scalarAmax = amax.count == 1 ? (amax[0] / 2688.0) : 0
        for r in 0 ..< rows {
            let rowAmaxScale = amax.count == 1 ? scalarAmax : (amax[r] / 2688.0)
            let cRow = r * packedCols
            let sRow = r * scaleCols
            let dRow = r * cols
            for b in 0 ..< scaleCols {
                let sc = e4m3[Int(scalesU8[sRow + b])] * rowAmaxScale
                let pBase = cRow + b * 8
                let oBase = dRow + b * 16
                for k in 0 ..< 8 {
                    let byte = Int(codesU8[pBase + k])
                    let lo = byte & 0x0F
                    let hi = (byte >> 4) & 0x0F
                    var v0 = fp4[lo & 7] * sc
                    if (lo & 8) != 0 { v0 = -v0 }
                    var v1 = fp4[hi & 7] * sc
                    if (hi & 8) != 0 { v1 = -v1 }
                    if let mult {
                        let m0 = mult.count == 1 ? mult[0] : (mult.count == rows ? mult[r] : mult[oBase + k * 2])
                        let m1 = mult.count == 1 ? mult[0] : (mult.count == rows ? mult[r] : mult[oBase + k * 2 + 1])
                        v0 = Float(Float16(v0)) * m0
                        v1 = Float(Float16(v1)) * m1
                    }
                    out[oBase + k * 2] = Float16(v0)
                    out[oBase + k * 2 + 1] = Float16(v1)
                }
            }
        }
        return out
    }

    /// Computes Majorana-1's anti-diagonal `wave_gamma` tile map `[rb, cb]` as `UInt16`.
    public static func buildWaveMapU16(rb: Int, cb: Int) -> [UInt16] {
        var starts: [(Int, Int)] = []
        starts.reserveCapacity(rb + cb - 1)
        for r in stride(from: rb - 1, through: 0, by: -1) { starts.append((r, cb - 1)) }
        for c in stride(from: cb - 2, through: 0, by: -1) { starts.append((0, c)) }
        var waves: [[(Int, Int)]] = []
        waves.reserveCapacity(starts.count + 1)
        for (sr, sc) in starts {
            var pos: [(Int, Int)] = []
            var r = sr, c = sc
            while r < rb && c >= 0 {
                pos.append((r, c))
                r += 1
                c -= 1
            }
            waves.append(pos)
        }
        waves.insert(waves[rb - 1], at: rb)
        var idx = [UInt16](repeating: 0, count: rb * cb)
        for (w, wave) in waves.enumerated() {
            for (jm, jn) in wave {
                idx[jm * cb + jn] = UInt16(w)
            }
        }
        return idx
    }

    /// Builds the 9×9 orthonormal DCT-II matrix used by `embed.safetensors`.
    public static func buildDCT9() -> [Float] {
        var out = [Float](repeating: 0, count: 81)
        let s0 = sqrt(1.0 / 9.0)
        let sk = sqrt(2.0 / 9.0)
        for k in 0 ..< 9 {
            let scale = k == 0 ? s0 : sk
            for n in 0 ..< 9 {
                out[k * 9 + n] = Float(scale * cos(Double.pi * Double(k) * (Double(n) + 0.5) / 9.0))
            }
        }
        return out
    }
}
