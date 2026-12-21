import Darwin
import Foundation
import simd

public enum LocalFileReadError: Error, Sendable, Equatable {
    case notRegularFile
    case tooLarge(limitBytes: Int)
    case unreadable

    public func message(fileName: String, kindLabel: String = "local file") -> String {
        switch self {
        case .notRegularFile:
            "Refused \(fileName): only regular local files (no symlinks, pipes, or devices) are allowed."
        case .tooLarge(let limitBytes):
            "Refused \(fileName): exceeds the \(max(1, limitBytes / (1024 * 1024))) MiB \(kindLabel) cap."
        case .unreadable:
            "Could not read \(fileName) as UTF-8 text."
        }
    }
}

/// Non-blocking, no-follow, regular-file-only bounded UTF-8 reader safe for off-MainActor use.
public enum SafeLocalFileReader {
    public static let defaultMaxBytes = 16 * 1024 * 1024

    public static func readUTF8(url: URL, maxBytes: Int = defaultMaxBytes) -> Result<String, LocalFileReadError> {
        guard maxBytes > 0 else { return .failure(.tooLarge(limitBytes: 0)) }
        let fd = Darwin.open(url.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { return .failure(.notRegularFile) }
        var st = stat()
        guard Darwin.fstat(fd, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else {
            Darwin.close(fd)
            return .failure(.notRegularFile)
        }
        if st.st_size > Int64(maxBytes) {
            Darwin.close(fd)
            return .failure(.tooLarge(limitBytes: maxBytes))
        }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        guard let data = try? handle.read(upToCount: maxBytes + 1) else {
            return .failure(.unreadable)
        }
        if data.count > maxBytes {
            return .failure(.tooLarge(limitBytes: maxBytes))
        }
        guard let raw = String(data: data, encoding: .utf8) else {
            return .failure(.unreadable)
        }
        return .success(raw)
    }
}

public struct UnifiedDiffLine: Identifiable, Sendable, Equatable {
    public enum Kind: Sendable, Equatable { case context, added, removed, truncated }
    public let id: Int
    public let kind: Kind
    public let text: String
}

/// Bounded LCS unified line diff for inline agent notebook cell review.
public enum UnifiedLineDiff {
    public static func compute(
        old: String,
        new: String,
        contextLines: Int = 2,
        maxLines: Int = 60
    ) -> [UnifiedDiffLine] {
        let oldLines = old.isEmpty ? [] : old.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let newLines = new.isEmpty ? [] : new.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var prefix = 0
        while prefix < oldLines.count && prefix < newLines.count && oldLines[prefix] == newLines[prefix] {
            prefix += 1
        }
        var suffix = 0
        while suffix < (oldLines.count - prefix) && suffix < (newLines.count - prefix)
                && oldLines[oldLines.count - 1 - suffix] == newLines[newLines.count - 1 - suffix] {
            suffix += 1
        }
        let midOld = Array(oldLines[prefix..<(oldLines.count - suffix)])
        let midNew = Array(newLines[prefix..<(newLines.count - suffix)])
        if midOld.isEmpty && midNew.isEmpty { return [] }

        var raw: [(UnifiedDiffLine.Kind, String)] = []
        let ctxStart = max(0, prefix - max(0, contextLines))
        for i in ctxStart..<prefix { raw.append((.context, oldLines[i])) }

        if midOld.count * midNew.count <= 25_000 {
            let m = midOld.count
            let n = midNew.count
            var dp = Array(repeating: Array(repeating: 0, count: n + 1), count: m + 1)
            if m > 0 && n > 0 {
                for i in stride(from: m - 1, through: 0, by: -1) {
                    for j in stride(from: n - 1, through: 0, by: -1) {
                        if midOld[i] == midNew[j] {
                            dp[i][j] = dp[i + 1][j + 1] + 1
                        } else {
                            dp[i][j] = max(dp[i + 1][j], dp[i][j + 1])
                        }
                    }
                }
            }
            var i = 0
            var j = 0
            while i < m || j < n {
                if i < m && j < n && midOld[i] == midNew[j] {
                    raw.append((.context, midOld[i]))
                    i += 1
                    j += 1
                } else if i < m && (j == n || dp[i + 1][j] >= dp[i][j + 1]) {
                    raw.append((.removed, midOld[i]))
                    i += 1
                } else {
                    raw.append((.added, midNew[j]))
                    j += 1
                }
            }
        } else {
            for line in midOld { raw.append((.removed, line)) }
            for line in midNew { raw.append((.added, line)) }
        }

        let tailEnd = min(newLines.count, newLines.count - suffix + max(0, contextLines))
        for i in (newLines.count - suffix)..<tailEnd { raw.append((.context, newLines[i])) }

        let cap = max(1, maxLines)
        if raw.count <= cap {
            return raw.enumerated().map { UnifiedDiffLine(id: $0.offset, kind: $0.element.0, text: $0.element.1) }
        }
        let keptCount = max(0, cap - 1)
        let omitted = raw.count - keptCount
        var result = raw.prefix(keptCount).enumerated().map {
            UnifiedDiffLine(id: $0.offset, kind: $0.element.0, text: $0.element.1)
        }
        result.append(UnifiedDiffLine(id: keptCount, kind: .truncated, text: "… (+\(omitted) more diff lines omitted)"))
        return result
    }
}

public enum BioTrajectoryPreset: String, CaseIterable, Identifiable, Sendable {
    case ubiquitin = "Ubiquitin (1UBQ · 20 conf.)"
    case adenylateKinase = "Adenylate Kinase (50 µs)"
    public var id: Self { self }

    public var residueCount: Int { self == .ubiquitin ? 76 : 112 }
    public var frameCount: Int { self == .ubiquitin ? 20 : 50 }
    public var benchmarkCaption: String {
        switch self {
        case .ubiquitin: "20 conformations · upstream BioEmu2-MLX ref: 12.7 s on MacBook"
        case .adenylateKinase: "50 µs open↔closed lid trajectory · upstream ref: 64 min on MacBook"
        }
    }
    public var unitSuffix: String { self == .ubiquitin ? "conf" : "µs" }
}

public enum PDBParseError: Error, Sendable, Equatable {
    case notRegularFile
    case tooLarge(limitBytes: Int)
    case unreadable
    case insufficientAtoms

    public func message(fileName: String) -> String {
        switch self {
        case .notRegularFile:
            "Refused \(fileName): only regular local files (no symlinks, pipes, or devices) are allowed."
        case .tooLarge(let limitBytes):
            "Refused \(fileName): exceeds the \(max(1, limitBytes / (1024 * 1024))) MiB local PDB viewer cap (use marimo for large multi-frame trajectories)."
        case .unreadable:
            "Could not read \(fileName) as UTF-8 text."
        case .insufficientAtoms:
            "Could not parse at least 4 Cα ATOM coordinates from \(fileName)."
        }
    }
}

public struct ParsedPDBBackbone: Sendable, Equatable {
    public static let defaultMaxBytes = SafeLocalFileReader.defaultMaxBytes
    public static let maxFrames = 120
    public static let maxAtomsPerFrame = 1_200

    public let fileName: String
    public let sourcePath: String?
    public let frames: [[SIMD3<Float>]]
    public let secondaryKinds: [[UInt8]] // 0 = loop, 1 = helix, 2 = sheet
    public let rmsdSeriesAngstrom: [Double]
    public let radiusOfGyrationAngstrom: [Double]
    public let truncatedFrames: Bool
    public let bFactors: [[Float]]
    public let bFactorMin: Float?
    public let bFactorMax: Float?

    public init(
        fileName: String, sourcePath: String?, frames: [[SIMD3<Float>]], secondaryKinds: [[UInt8]],
        rmsdSeriesAngstrom: [Double], radiusOfGyrationAngstrom: [Double], truncatedFrames: Bool,
        bFactors: [[Float]] = [], bFactorMin: Float? = nil, bFactorMax: Float? = nil
    ) {
        self.fileName = fileName
        self.sourcePath = sourcePath
        self.frames = frames
        self.secondaryKinds = secondaryKinds
        self.rmsdSeriesAngstrom = rmsdSeriesAngstrom
        self.radiusOfGyrationAngstrom = radiusOfGyrationAngstrom
        self.truncatedFrames = truncatedFrames
        self.bFactors = bFactors
        self.bFactorMin = bFactorMin ?? bFactors.joined().min()
        self.bFactorMax = bFactorMax ?? bFactors.joined().max()
    }

    public var bFactorRange: (min: Float, max: Float)? {
        guard let bFactorMin, let bFactorMax else { return nil }
        return (bFactorMin, bFactorMax)
    }

    public func bFactors(atFrameIndex index: Int) -> [Float]? {
        // A missing field must never shift the remaining values onto different residues.
        guard frames.indices.contains(index), bFactors.indices.contains(index),
              bFactors[index].count == frames[index].count else { return nil }
        return bFactors[index]
    }

    public var frameCount: Int { frames.count }
    public var isTrajectory: Bool { frames.count > 1 }
    public var coords: [SIMD3<Float>] { frames.first ?? [] }
    public var secondaryKind: [UInt8] { secondaryKinds.first ?? [] }

    public func frameIndex(forProgress progress: Double) -> Int {
        guard frames.count > 1 else { return 0 }
        let clamped = min(1.0, max(0.0, progress))
        return min(frames.count - 1, max(0, Int((clamped * Double(frames.count - 1)).rounded())))
    }

    public func frame(atProgress progress: Double) -> (coords: [SIMD3<Float>], kinds: [UInt8], rmsdAngstrom: Double, rgAngstrom: Double, index: Int) {
        let idx = frameIndex(forProgress: progress)
        let pts = frames.indices.contains(idx) ? frames[idx] : coords
        let kinds = secondaryKinds.indices.contains(idx) ? secondaryKinds[idx] : secondaryKind
        let rmsd = rmsdSeriesAngstrom.indices.contains(idx) ? rmsdSeriesAngstrom[idx] : 0.0
        let rg = radiusOfGyrationAngstrom.indices.contains(idx) ? radiusOfGyrationAngstrom[idx] : 0.0
        return (pts, kinds, rmsd, rg, idx)
    }

    public static func parse(url: URL, maxBytes: Int = defaultMaxBytes) -> Result<ParsedPDBBackbone, PDBParseError> {
        let readResult = SafeLocalFileReader.readUTF8(url: url, maxBytes: maxBytes)
        let raw: String
        switch readResult {
        case .success(let text): raw = text
        case .failure(.notRegularFile): return .failure(.notRegularFile)
        case .failure(.tooLarge(let limit)): return .failure(.tooLarge(limitBytes: limit))
        case .failure(.unreadable): return .failure(.unreadable)
        }
        return parseText(raw, fileName: url.lastPathComponent, sourcePath: url.path)
    }

    public static func parseText(_ raw: String, fileName: String, sourcePath: String? = nil) -> Result<ParsedPDBBackbone, PDBParseError> {
        var rawFrames: [[SIMD3<Float>]] = []
        var factors: [[Float]] = []
        var currentFactors: [Float] = []
        var current: [SIMD3<Float>] = []
        current.reserveCapacity(256)
        var truncated = false

        func flushCurrent() {
            defer { currentFactors = [] }
            guard current.count >= 4 else {
                current.removeAll(keepingCapacity: true)
                return
            }
            if rawFrames.count < maxFrames {
                rawFrames.append(current)
                factors.append(currentFactors)
            } else {
                truncated = true
            }
            current = []
            current.reserveCapacity(256)
        }

        for line in raw.split(whereSeparator: \.isNewline) {
            if line.hasPrefix("MODEL") {
                if !current.isEmpty { flushCurrent() }
                if rawFrames.count >= maxFrames { truncated = true; break }
                continue
            }
            if line.hasPrefix("ENDMDL") {
                flushCurrent()
                if rawFrames.count >= maxFrames { continue }
                continue
            }
            if rawFrames.count >= maxFrames {
                if line.hasPrefix("ATOM  ") || line.hasPrefix("HETATM") {
                    truncated = true
                    break
                }
                continue
            }
            guard current.count < maxAtomsPerFrame else { continue }
            guard line.hasPrefix("ATOM  ") || line.hasPrefix("HETATM"), line.count >= 54 else { continue }
            let chars = Array(line)
            let atomName = String(chars[12..<16]).trimmingCharacters(in: .whitespaces)
            guard atomName == "CA" else { continue }
            let altLoc = chars[16]
            guard altLoc == " " || altLoc == "A" || altLoc == "1" else { continue }
            guard let x = Float(String(chars[30..<38]).trimmingCharacters(in: .whitespaces)),
                  let y = Float(String(chars[38..<46]).trimmingCharacters(in: .whitespaces)),
                  let z = Float(String(chars[46..<54]).trimmingCharacters(in: .whitespaces)),
                  x.isFinite, y.isFinite, z.isFinite else { continue }
            current.append(SIMD3<Float>(x, y, z))
            if chars.count >= 66, let b = Float(String(chars[60..<66]).trimmingCharacters(in: .whitespaces)), b.isFinite {
                currentFactors.append(b)
            }
        }
        if !current.isEmpty { flushCurrent() }
        guard !rawFrames.isEmpty else { return .failure(.insufficientAtoms) }

        // Center each conformation in raw Angstrom space for physically meaningful Rg and Cα-RMSD vs Frame 0.
        var centeredRawFrames: [[SIMD3<Float>]] = []
        centeredRawFrames.reserveCapacity(rawFrames.count)
        var rgValues: [Double] = []
        rgValues.reserveCapacity(rawFrames.count)
        var maxRadius: Float = 1.0

        for frame in rawFrames {
            let center = frame.reduce(SIMD3<Float>.zero, +) / Float(frame.count)
            let centered = frame.map { $0 - center }
            var sumSq: Double = 0
            for p in centered {
                let len = simd_length(p)
                if len > maxRadius { maxRadius = len }
                sumSq += Double(len * len)
            }
            rgValues.append((sumSq / Double(centered.count)).squareRoot())
            centeredRawFrames.append(centered)
        }

        let refFrame = centeredRawFrames[0]
        var rmsdValues: [Double] = []
        rmsdValues.reserveCapacity(centeredRawFrames.count)
        for (idx, frame) in centeredRawFrames.enumerated() {
            if idx == 0 {
                rmsdValues.append(0.0)
                continue
            }
            let count = min(refFrame.count, frame.count)
            guard count > 0 else { rmsdValues.append(0.0); continue }
            var sqSum: Double = 0
            for i in 0..<count {
                let d = frame[i] - refFrame[i]
                sqSum += Double(simd_length_squared(d))
            }
            rmsdValues.append((sqSum / Double(count)).squareRoot())
        }

        let scale = 8.5 / max(1.0, maxRadius)
        var normFrames: [[SIMD3<Float>]] = []
        var allKinds: [[UInt8]] = []
        normFrames.reserveCapacity(centeredRawFrames.count)
        allKinds.reserveCapacity(centeredRawFrames.count)
        for frame in centeredRawFrames {
            let norm = frame.map { $0 * scale }
            var kinds = [UInt8](repeating: 0, count: norm.count)
            for i in 1..<(norm.count - 1) {
                let v1 = simd_normalize(norm[i] - norm[i - 1])
                let v2 = simd_normalize(norm[i + 1] - norm[i])
                let dot = simd_dot(v1, v2)
                if dot > 0.65 { kinds[i] = 2 } else if dot > 0.15 { kinds[i] = 1 } else { kinds[i] = 0 }
            }
            normFrames.append(norm)
            allKinds.append(kinds)
        }

        return .success(ParsedPDBBackbone(
            fileName: fileName,
            sourcePath: sourcePath,
            frames: normFrames,
            secondaryKinds: allKinds,
            rmsdSeriesAngstrom: rmsdValues,
            radiusOfGyrationAngstrom: rgValues,
            truncatedFrames: truncated,
            bFactors: factors.allSatisfy(\.isEmpty) ? [] : factors
        ))
    }

    public static func synthetic(preset: BioTrajectoryPreset, progress: Double) -> ([SIMD3<Float>], [UInt8]) {
        let n = preset.residueCount
        let t = Float(progress)
        let phase = t * Float.pi * 2.0
        var pts: [SIMD3<Float>] = []
        var kinds: [UInt8] = []
        pts.reserveCapacity(n)
        kinds.reserveCapacity(n)
        for i in 0..<n {
            let u = Float(i) / Float(max(1, n - 1))
            let a = u * Float.pi * (preset == .ubiquitin ? 6.5 : 9.0)
            let isHelix = (i % 24) < 10
            let isSheet = !isHelix && (i % 24) < 18
            let hinge = preset == .adenylateKinase && i > n / 2
                ? sin(phase * 0.5) * 2.4 * ((u - 0.5) * 2.0)
                : sin(phase + u * 4.0) * 0.55
            let r: Float = isHelix ? 2.4 : (isSheet ? 4.2 : 3.1)
            let x = cos(a) * r + hinge
            let y = (u - 0.5) * 14.0 + (isSheet ? sin(u * 18.0) * 0.45 : 0)
            let z = sin(a) * r + cos(phase + u * 3.0) * (isHelix ? 0.25 : 0.75)
            pts.append(SIMD3<Float>(x, y, z))
            kinds.append(isHelix ? 1 : (isSheet ? 2 : 0))
        }
        return (pts, kinds)
    }
}

/// Pure helpers for privacy-first notebook launch defaults and strict loopback URL validation.
public enum NotebookLaunchDefaults {
    public static func defaultMode(
        origin: String,
        trustState: String,
        runtimeKind: String,
        dependencies: [String]
    ) -> (trust: String, runtime: String) {
        if trustState != "sourceOnly" {
            return (trustState, runtimeKind)
        }
        // External imports never auto-promote to localTrusted even when mlx/bioemu appears in deps.
        if origin.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "import" {
            return ("wasm", "wasm")
        }
        let needsAppleSiliconLocal = dependencies.contains { dep in
            let low = dep.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            return low == "mlx" || low.hasPrefix("mlx") || low.hasPrefix("bioemu")
        }
        return needsAppleSiliconLocal ? ("localTrusted", "localPython") : ("wasm", "wasm")
    }

    public static func sanitizedVersion(_ raw: String?) -> String {
        let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let ok = !trimmed.isEmpty && trimmed.count <= 24 && trimmed.allSatisfy { $0.isNumber || $0 == "." }
        return ok ? trimmed : "0.26.1"
    }

    public static func validatedLoopbackURL(loopbackURL: String, port: UInt16, isRunning: Bool) -> URL? {
        guard isRunning, port > 0 else { return nil }
        guard let url = URL(string: loopbackURL),
              url.scheme == "http",
              url.host == "127.0.0.1",
              url.port == Int(port) else {
            return nil
        }
        return url
    }
}
